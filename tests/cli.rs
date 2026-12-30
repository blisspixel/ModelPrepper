use clap::Parser;
use modelprepper::cli::{
    Cli, ColorMode, Command as AppCommand, CommandOutput, ConfigCommand, View, execute, execute_in,
    pretty_output, read_text,
};
use std::fs;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

fn binary(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .args(args)
        .output()
        .unwrap()
}

fn discovery_fixture() -> serde_json::Value {
    serde_json::json!({
        "schema_version":2,"sort":"created","retrieved_at_utc":"2026-12-01T00:00:00Z",
        "publisher_host":"huggingface.co","network_route":"direct",
        "query":{"author":"example","limit":10,"max_pages":1},
        "pages_fetched":1,"partial":false,"truncated_at_page_limit":false,
        "candidates":[{"position":0,"repo_id":"example/tiny","commit":"a".repeat(40),"gated":false,"private":false}],
        "ranked":true,"absence_implies_removal":true,"license_verified":true,
        "transfer_authorized":true,"network_contact":true,"guidance":"fake"
    })
}

#[test]
fn discovery_rejects_invalid_saved_queries_and_mixed_schema_metadata() {
    use modelprepper::hub_discovery::{MAX_SNAPSHOT_BYTES, load_snapshot};
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("scan.json");
    let read = |value: &serde_json::Value| {
        fs::write(&file, value.to_string()).unwrap();
        load_snapshot(&file)
    };
    for (field, value) in [
        ("limit", 0.into()),
        ("limit", 101.into()),
        ("max_pages", 0.into()),
        ("max_pages", 6.into()),
        ("author", " ".into()),
        ("author", "a".repeat(81).into()),
        ("filter", "a".repeat(81).into()),
        ("search", "a".repeat(121).into()),
        ("search", "a\u{202e}b".into()),
        ("filter", "\tx".into()),
    ] {
        let mut data = discovery_fixture();
        data["query"][field] = value;
        assert!(read(&data).is_err(), "{data}");
    }
    let mut data = discovery_fixture();
    data["query"]["filter"] = "gguf".into();
    data["query"]["author"] = serde_json::Value::Null;
    let current = read(&data).unwrap();
    data["schema_version"] = 1.into();
    assert!(read(&data).is_err());
    data.as_object_mut().unwrap().remove("sort");
    assert!(read(&data).is_err());
    data["candidates"][0]["commit"] = serde_json::Value::Null;
    data["candidates"][0]["created_at"] = "2026-12-01T00:00:00Z".into();
    assert!(read(&data).is_err());
    data["candidates"][0]
        .as_object_mut()
        .unwrap()
        .remove("created_at");
    let legacy = read(&data).unwrap();
    assert!(modelprepper::hub_discovery::compare_snapshots(&legacy, &current).is_err());
    fs::File::create(&file)
        .unwrap()
        .set_len(MAX_SNAPSHOT_BYTES as u64 + 1)
        .unwrap();
    assert_eq!(load_snapshot(&file).unwrap_err().code, "snapshot_too_large");
}

#[test]
fn discovery_preserves_prior_files_and_bounds_untrusted_rows() {
    use modelprepper::hub_discovery::{MAX_TOTAL_CANDIDATES, load_snapshot, save_snapshot};
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("baseline.json");
    let mut data = discovery_fixture();
    data["publisher_host"] = "".into();
    data["network_route"] = "".into();
    fs::write(&file, data.to_string()).unwrap();
    let snapshot = load_snapshot(&file).unwrap();
    assert_eq!(snapshot.publisher_host, "huggingface.co");
    assert_eq!(snapshot.network_route, "offline");
    assert!(save_snapshot(&file, &snapshot).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), data.to_string());
    #[cfg(unix)]
    {
        let link = root.join("linked.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(load_snapshot(&link).unwrap_err().code, "symlink_rejected");
        assert_eq!(
            save_snapshot(&link, &snapshot).unwrap_err().code,
            "symlink_rejected"
        );
    }
    let mut oversized = snapshot;
    let row = oversized.candidates[0].clone();
    oversized.candidates = (0..=MAX_TOTAL_CANDIDATES)
        .map(|index| {
            let mut item = row.clone();
            item.repo_id = format!("example/item-{index}");
            item
        })
        .collect();
    let incoming = root.join("incoming.json");
    fs::write(&incoming, serde_json::to_vec(&oversized).unwrap()).unwrap();
    assert_eq!(
        load_snapshot(&incoming).unwrap_err().code,
        "invalid_discovery_snapshot"
    );
}

#[test]
fn discovery_text_distinguishes_private_changes_and_incomplete_baselines() {
    let dir = TempDir::new().unwrap();
    let old = dir.path().join("old.json");
    let new = dir.path().join("new.json");
    let mut data = discovery_fixture();
    let show = |args: &[&str]| {
        let cli = Cli::try_parse_from(
            ["modelprepper", "discover-hub"]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap();
        let view = View {
            text: true,
            ..View::piped()
        };
        let CommandOutput::Text { body, ok } = execute_in(cli, view).unwrap() else {
            panic!()
        };
        assert!(ok);
        body
    };
    let args = [
        "--from-snapshot",
        new.to_str().unwrap(),
        "--previous",
        old.to_str().unwrap(),
    ];
    fs::write(&old, data.to_string()).unwrap();
    fs::write(&new, data.to_string()).unwrap();
    let unchanged = show(&args);
    assert!(unchanged.contains("1 unchanged") && !unchanged.contains("Partial scan"));
    data["interrupted_reason"] = "request failed".into();
    fs::write(&old, data.to_string()).unwrap();
    data["interrupted_reason"] = serde_json::Value::Null;
    data["candidates"][0]["private"] = true.into();
    data["candidates"][0]["gated"] = true.into();
    data["candidates"][0]["pipeline_tag"] = "text-generation".into();
    fs::write(&new, data.to_string()).unwrap();
    let changed = show(&args);
    assert!(
        changed.contains("Partial scan") && changed.contains("same commit / access flags changed")
    );
    let snapshot = show(&args[..2]);
    assert!(
        snapshot.contains("createdAt unknown")
            && snapshot.contains("text-generation, gated, private")
    );
    data["candidates"][0]["gated"] = false.into();
    fs::write(&new, data.to_string()).unwrap();
    assert!(show(&args).contains("same commit / access flags changed"));
}

#[test]
fn chronological_inbox_replays_offline_and_rejects_unrelated_baselines() {
    let dir = TempDir::new().unwrap();
    let old = dir.path().join("old.json");
    let new = dir.path().join("new.json");
    let mut data = discovery_fixture();
    fs::write(&old, data.to_string()).unwrap();
    data["retrieved_at_utc"] = serde_json::json!("2026-12-02T00:00:00Z");
    data["candidates"][0]["commit"] = serde_json::json!("b".repeat(40));
    data["truncated_at_page_limit"] = true.into();
    fs::write(&new, data.to_string()).unwrap();
    let compare = |a: &std::path::Path, b: &std::path::Path| {
        binary(&[
            "discover-hub",
            "--previous",
            a.to_str().unwrap(),
            "--from-snapshot",
            b.to_str().unwrap(),
            "--json",
        ])
    };
    let output = compare(&old, &new);
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["current_partial"], true);
    assert_eq!(report["changes"][0]["revision"], "commit_changed");
    assert_eq!(report["changes"][0]["previous_commit"], "a".repeat(40));
    for flag in [
        "ranked",
        "network_contact",
        "transfer_authorized",
        "absence_implies_removal",
        "license_verified",
    ] {
        assert_eq!(report[flag], false);
    }
    assert!(!compare(&new, &old).status.success());
    data["publisher_host"] = "other.example".into();
    fs::write(&new, data.to_string()).unwrap();
    assert!(!compare(&old, &new).status.success());
    data["publisher_host"] = "huggingface.co".into();
    data["query"]["author"] = "other".into();
    fs::write(&new, data.to_string()).unwrap();
    assert!(!compare(&old, &new).status.success());
    data["query"]["author"] = "example".into();
    data["candidates"][0]["commit"] = "main".into();
    fs::write(&new, data.to_string()).unwrap();
    assert!(!compare(&old, &new).status.success());
    data["candidates"][0]["commit"] = "b".repeat(40).into();
    let duplicate = data["candidates"][0].clone();
    data["candidates"].as_array_mut().unwrap().push(duplicate);
    fs::write(&new, data.to_string()).unwrap();
    assert!(!compare(&old, &new).status.success());
}

#[test]
fn native_cli_reports_version_help_and_argument_failures() {
    for args in [
        vec!["--version"],
        vec!["--help"],
        vec!["config", "--help"],
        vec!["plan", "--help"],
        vec!["budget", "--help"],
        vec!["kit", "--help"],
        vec!["readiness", "--help"],
        vec!["resolve", "--help"],
        vec!["init", "--help"],
        vec!["status", "--help"],
        vec!["propose", "--help"],
        vec!["proposals", "--help"],
        vec!["decide", "--help"],
        vec!["fetch", "--help"],
        vec!["replica", "--help"],
        vec!["rebuild", "--help"],
        vec!["import", "--help"],
        vec!["watch", "--help"],
        vec!["update", "--help"],
    ] {
        let output = binary(&args);
        assert!(output.status.success());
        assert!(!output.stdout.is_empty());
    }
    let dir = TempDir::new().unwrap();
    let missing_config = dir.path().join("missing-config.toml");
    for args in [
        vec![],
        vec!["pull"],
        vec!["plan"],
        vec!["config", "check"],
        vec![
            "plan",
            "--config",
            "x",
            "--inventory",
            "x",
            "--available-bytes",
            "-1",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .env("MODELPREPPER_CONFIG", &missing_config)
            .args(&args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "expected failure for {args:?}");
    }
}

#[test]
fn saved_review_commands_are_offline_bounded_and_report_missing_exact_ids() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(
        &config,
        toml::to_string(&modelprepper::Config::default_for(
            "catalog".into(),
            "models".into(),
        ))
        .unwrap(),
    )
    .unwrap();
    assert!(
        binary(&["init", "--config", config.to_str().unwrap()])
            .status
            .success()
    );
    let list = binary(&[
        "proposals",
        "--config",
        config.to_str().unwrap(),
        "list",
        "--limit",
        "1",
    ]);
    assert!(list.status.success(), "{list:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&list.stdout).unwrap()["proposals"],
        serde_json::json!([])
    );
    for args in [
        vec![
            "proposals",
            "--config",
            config.to_str().unwrap(),
            "list",
            "--limit",
            "0",
        ],
        vec![
            "proposals",
            "--config",
            config.to_str().unwrap(),
            "show",
            "--plan",
            "bad",
        ],
        vec![
            "decide",
            "--config",
            config.to_str().unwrap(),
            "--plan",
            "bad",
            "--decision",
            "reject",
        ],
        vec![
            "decide",
            "--config",
            config.to_str().unwrap(),
            "--plan",
            "bad",
            "--decision",
            "approve",
        ],
        vec![
            "propose",
            "--config",
            config.to_str().unwrap(),
            "--repo",
            "bad",
        ],
    ] {
        assert!(!binary(&args).status.success());
    }
}

#[test]
fn creates_valid_config_without_creating_a_vault_or_overwriting_user_files() {
    let dir = TempDir::new().unwrap();
    let output = dir.path().join("config.toml");
    let catalog = dir.path().join("catalog");
    let volume = dir.path().join("models");
    let args = [
        "config",
        "init",
        "--output",
        output.to_str().unwrap(),
        "--catalog",
        catalog.to_str().unwrap(),
        "--volume",
        volume.to_str().unwrap(),
    ];
    let result = binary(&args);
    assert!(result.status.success(), "{:?}", result);
    let body: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(body["vault_initialized"], false);
    assert!(!catalog.exists());
    assert!(!volume.exists());
    let before = fs::read(&output).unwrap();
    let again = binary(&args);
    assert!(!again.status.success());
    assert_eq!(fs::read(&output).unwrap(), before);
    let error: serde_json::Value = serde_json::from_slice(&again.stderr).unwrap();
    assert_eq!(error["error"]["code"], "config_write_failed");
    let check = binary(&["config", "check", "--config", output.to_str().unwrap()]);
    assert!(check.status.success());
    let json: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(json["watch_count"], 0);
}

#[test]
fn plan_output_is_json_and_cannot_authorize_local_inventory() {
    let result = binary(&[
        "plan",
        "--config",
        "examples/config.toml",
        "--inventory",
        "tests/fixtures/inventory.json",
        "--available-bytes",
        "500000000000",
    ]);
    assert!(result.status.success(), "{result:?}");
    let plan: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(plan["payload_bytes"], 5504);
    assert_eq!(plan["transfer_authorized"], false);
    assert_eq!(plan["mode"], "offline_preview");
    assert_eq!(plan["workspace_bytes"], serde_json::Value::Null);
    assert!(result.stderr.is_empty());
}

#[test]
fn invalid_and_missing_metadata_fail_with_machine_readable_errors() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("bad.toml");
    fs::write(&path, "schema_version = 2").unwrap();
    let result = binary(&["config", "check", "--config", path.to_str().unwrap()]);
    assert!(!result.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result.stderr).unwrap()["error"]["code"],
        "invalid_config"
    );
    let missing = binary(&[
        "config",
        "check",
        "--config",
        dir.path().join("missing").to_str().unwrap(),
    ]);
    assert!(!missing.status.success());
    let input = dir.path().join("inventory.json");
    fs::write(&input, "{}").unwrap();
    let invalid = binary(&[
        "plan",
        "--config",
        "examples/config.toml",
        "--inventory",
        input.to_str().unwrap(),
        "--available-bytes",
        "1",
    ]);
    assert!(!invalid.status.success());
}

#[test]
fn metadata_reader_is_bounded_utf8_and_accepts_a_bom() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("input");
    assert_eq!(read_text(&path).unwrap_err().code, "input_read_failed");
    fs::write(&path, [0xff, 0xfe]).unwrap();
    assert_eq!(read_text(&path).unwrap_err().code, "invalid_encoding");
    fs::write(&path, "\u{feff}hello").unwrap();
    assert_eq!(read_text(&path).unwrap(), "hello");
    fs::write(&path, vec![b'a'; 2 * 1024 * 1024]).unwrap();
    assert_eq!(read_text(&path).unwrap().len(), 2 * 1024 * 1024);
    fs::write(&path, vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(read_text(&path).unwrap_err().code, "input_too_large");
}

#[test]
fn library_cli_has_the_same_errors_as_the_binary() {
    let dir = TempDir::new().unwrap();
    // A parent that is a file cannot hold a config, so the write fails.
    fs::write(dir.path().join("absent"), b"a file").unwrap();
    let output = dir.path().join("absent/config.toml");
    let cli = Cli::try_parse_from([
        "modelprepper",
        "config",
        "init",
        "--output",
        output.to_str().unwrap(),
        "--catalog",
        "catalog",
        "--volume",
        "models",
    ])
    .unwrap();
    let error = execute(cli).unwrap_err();
    assert_eq!(error.code, "config_write_failed");
    assert!(error.to_string().contains("config_write_failed"));
    let _: &dyn std::error::Error = &error;
    let cli = Cli {
        help: None,
        pretty: false,
        json: false,
        quiet: false,
        color: ColorMode::Auto,
        command: AppCommand::Setup(modelprepper::cli::SetupCommand::Config {
            command: ConfigCommand::Init {
                output,
                catalog: "".into(),
                volume: "models".into(),
            },
        }),
    };
    assert!(execute(cli).is_err());
}

#[test]
fn native_vault_commands_resolve_paths_from_config_and_status_stays_offline() {
    let dir = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(
        &config,
        toml::to_string(&modelprepper::Config::default_for(
            "catalog".into(),
            "models".into(),
        ))
        .unwrap(),
    )
    .unwrap();
    for command in ["init", "status", "init"] {
        let output = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .current_dir(elsewhere.path())
            .args([command, "--config", config.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let body: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(body["state"], "ready");
        assert_eq!(body["volumes"][0]["state"], "mounted");
    }
    assert!(
        dir.path()
            .join("models/.modelprepper-volume.json")
            .is_file()
    );
    assert!(!elsewhere.path().join("models").exists());
    let brief = || {
        let output = binary(&["brief", "--config", config.to_str().unwrap(), "--json"]);
        assert!(output.status.success(), "{output:?}");
        let raw = String::from_utf8(output.stdout).unwrap();
        assert!(!raw.contains(dir.path().file_name().unwrap().to_str().unwrap()));
        let data: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(data["network_contact"], false);
        assert_eq!(data["recorded_originals"], 0);
        assert!(data.get("vault_id").is_none());
        data
    };
    assert_eq!(brief()["unavailable_volumes"], 0);
    fs::rename(dir.path().join("models"), dir.path().join("unmounted")).unwrap();
    let missing = brief();
    assert_eq!(missing["unavailable_volumes"], 1);
    assert_eq!(missing["default_disk"], "unavailable");
    assert!(missing["default_free_bytes"].is_null());
    assert!(!dir.path().join("models").exists());
    for args in [
        vec!["resolve", "--repo", "bad"],
        vec!["status", "--config", "does-not-exist.toml"],
    ] {
        assert!(!binary(&args).status.success());
    }
}

#[test]
fn flag_help_describes_plan_repo_and_decision() {
    for (args, needle) in [
        (vec!["propose", "--help"], "Hugging Face repository"),
        (vec!["decide", "--help"], "Exact plan id"),
        (vec!["proposals", "show", "--help"], "Exact plan id"),
        (vec!["resolve", "--help"], "Branch, tag, or commit"),
    ] {
        let output = binary(&args);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(needle), "{text}");
    }
}

#[test]
fn overlapping_paths_fail_at_config_generation_and_check() {
    let dir = TempDir::new().unwrap();
    let output = dir.path().join("c3.toml");
    let created = binary(&[
        "config",
        "init",
        "--output",
        output.to_str().unwrap(),
        "--catalog",
        "x",
        "--volume",
        "x",
    ]);
    assert!(!created.status.success(), "{created:?}");
    assert!(!output.exists());
    let error: serde_json::Value = serde_json::from_slice(&created.stderr).unwrap();
    assert_eq!(error["error"]["code"], "overlapping_vault_paths");
    fs::write(
        &output,
        toml::to_string(&modelprepper::Config::default_for("x".into(), "x".into())).unwrap(),
    )
    .unwrap();
    let check = binary(&["config", "check", "--config", output.to_str().unwrap()]);
    assert!(!check.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&check.stderr).unwrap()["error"]["code"],
        "overlapping_vault_paths"
    );
    let dotted = dir.path().join("dotted.toml");
    let created = binary(&[
        "config",
        "init",
        "--output",
        dotted.to_str().unwrap(),
        "--catalog",
        "./models",
        "--volume",
        "models",
    ]);
    assert!(!created.status.success(), "{created:?}");
    assert!(!dotted.exists());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&created.stderr).unwrap()["error"]["code"],
        "unsafe_vault_path"
    );
}

#[test]
fn pretty_flag_indents_json_and_closed_stdout_does_not_panic() {
    assert!(pretty_output(true, false));
    assert!(pretty_output(false, true));
    assert!(!pretty_output(false, false));
    let dir = TempDir::new().unwrap();
    let output = dir.path().join("config.toml");
    assert!(
        binary(&[
            "config",
            "init",
            "--output",
            output.to_str().unwrap(),
            "--catalog",
            "catalog",
            "--volume",
            "models",
        ])
        .status
        .success()
    );
    let compact = binary(&["config", "check", "--config", output.to_str().unwrap()]);
    assert_eq!(
        compact.stdout.iter().filter(|byte| **byte == b'\n').count(),
        1
    );
    let pretty = binary(&[
        "config",
        "check",
        "--pretty",
        "--config",
        output.to_str().unwrap(),
    ]);
    assert!(pretty.status.success(), "{pretty:?}");
    assert!(pretty.stdout.windows(3).any(|bytes| bytes == b"\n  "));

    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .args(["config", "check", "--config", output.to_str().unwrap()])
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = Vec::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    let status = child.wait().unwrap();
    let stderr = String::from_utf8_lossy(&stderr);
    assert!(status.success(), "{status:?} {stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(!stderr.contains("Broken pipe"), "{stderr}");
}

#[test]
fn help_is_grouped_and_fits_eighty_columns() {
    let output = binary(&["--help"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.matches("Watches:").count(), 1);
    assert!(!text.contains("Approval stays blocked"));
    for needle in [
        "Keep verified copies of open-weight models on your own disks.",
        "Setup",
        "Review a source",
        "Local copies",
        "Preview",
        "Watches",
        "First run:",
    ] {
        assert!(text.contains(needle), "{needle} missing from {text}");
    }
    for line in text.lines() {
        assert!(line.chars().count() <= 80, "wide help line: {line}");
    }
    let config_help = String::from_utf8(binary(&["config", "--help"]).stdout).unwrap();
    assert!(
        config_help.contains("Create a config file"),
        "{config_help}"
    );
    assert!(config_help.contains("Check a config file"), "{config_help}");
    for line in config_help.lines() {
        assert!(line.chars().count() <= 80, "wide config help line: {line}");
    }
    // Without --config, status reads the standard location and names the next step.
    let dir = TempDir::new().unwrap();
    let absent = dir.path().join("nowhere/config.toml");
    let missing = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .arg("status")
        .env("MODELPREPPER_CONFIG", &absent)
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(error["error"]["code"], "config_not_found");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("config init")
    );
    let unknown = binary(&["status", "--no-such-flag"]);
    assert_eq!(unknown.status.code(), Some(2));
    let error: serde_json::Value = serde_json::from_slice(&unknown.stderr).unwrap();
    assert_eq!(error["error"]["code"], "invalid_usage");
}

#[test]
fn json_wins_over_local_text_format_and_text_is_available_in_a_pipe() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("empty-store");
    fs::create_dir(&store).unwrap();
    let text = binary(&[
        "local",
        "list",
        "--ollama-dir",
        store.to_str().unwrap(),
        "--format",
        "text",
    ]);
    assert!(text.status.success(), "{text:?}");
    let body = String::from_utf8(text.stdout).unwrap();
    assert!(body.contains("next:"), "{body}");
    assert!(!body.trim_start().starts_with('{'), "{body}");
    let forced = binary(&[
        "--json",
        "local",
        "list",
        "--ollama-dir",
        store.to_str().unwrap(),
        "--format",
        "text",
    ]);
    assert!(forced.status.success(), "{forced:?}");
    let value: serde_json::Value = serde_json::from_slice(&forced.stdout).unwrap();
    assert_eq!(value["schema_version"], 2);
    assert!(value["note"].as_str().unwrap().contains("--config"));
}

#[test]
fn offline_text_view_names_a_verdict_for_each_local_command() {
    let dir = TempDir::new().unwrap();
    // macOS runners keep TempDir under /var, which is a symlink. Vault paths reject that.
    let root = fs::canonicalize(dir.path()).unwrap();
    let config = root.join("c.toml");
    let view = View {
        text: true,
        json: false,
        color: true,
        stderr_terminal: true,
        columns: 80,
    };
    let created = execute_in(
        Cli::try_parse_from([
            "modelprepper",
            "config",
            "init",
            "--output",
            config.to_str().unwrap(),
            "--catalog",
            root.join("catalog").to_str().unwrap(),
            "--volume",
            root.join("models").to_str().unwrap(),
        ])
        .unwrap(),
        view,
    )
    .unwrap();
    match created {
        CommandOutput::Text { body, ok } => {
            assert!(ok, "{body}");
            assert!(body.contains("created"), "{body}");
        }
        CommandOutput::Json(value) => panic!("{value}"),
    }
    let commands = [
        vec![
            "modelprepper",
            "config",
            "check",
            "--config",
            config.to_str().unwrap(),
        ],
        vec!["modelprepper", "init", "--config", config.to_str().unwrap()],
        vec![
            "modelprepper",
            "status",
            "--config",
            config.to_str().unwrap(),
        ],
        vec![
            "modelprepper",
            "proposals",
            "--config",
            config.to_str().unwrap(),
            "list",
        ],
        vec![
            "modelprepper",
            "plan",
            "--config",
            "examples/config.toml",
            "--inventory",
            "tests/fixtures/inventory.json",
            "--available-bytes",
            "500000000000",
        ],
        vec![
            "modelprepper",
            "local",
            "list",
            "--ollama-dir",
            root.to_str().unwrap(),
        ],
    ];
    for args in commands {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        match execute_in(Cli::try_parse_from(&owned).unwrap(), view).unwrap() {
            CommandOutput::Text { body, ok } => {
                assert!(ok, "{body}");
                assert!(body.contains("next:"), "{body}");
            }
            CommandOutput::Json(value) => panic!("{value}"),
        }
    }
}

#[test]
fn readiness_text_and_json_agree_and_do_not_create_or_execute() {
    let dir = TempDir::new().unwrap();
    let model = dir.path().join("model");
    fs::create_dir(&model).unwrap();
    for (name, bytes) in [
        ("config.json", b"{}".as_slice()),
        ("tokenizer.json", br#"{"v":1}"#.as_slice()),
        ("model.safetensors", b"weights".as_slice()),
        ("chat_template.jinja", b"{{ content }}".as_slice()),
    ] {
        fs::write(model.join(name), bytes).unwrap();
    }
    let recipe = dir.path().join("recipe.json");
    fs::write(
        &recipe,
        r#"{
  "schema_version": 1,
  "profile": "publisher-safetensors-text-v1",
  "model": {
    "endpoint": "https://huggingface.co",
    "repo_id": "example/model",
    "resolved_revision": "0123456789abcdef0123456789abcdef01234567",
    "files": [
      {"path": "config.json", "role": "config", "capability": "text-generation", "need": "required", "retention": "retained", "size_bytes": 2, "sha256": "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"},
      {"path": "tokenizer.json", "role": "tokenizer", "capability": "text-generation", "need": "required", "retention": "retained", "size_bytes": 7, "sha256": "afbf9d0f3560b0fd7795e81c42a0a79ee6b6fc67e064f77826aee642cad28d91"},
      {"path": "model.safetensors", "role": "weight", "capability": "text-generation", "need": "required", "retention": "retained", "size_bytes": 7, "sha256": "9a129038d9a00aed0cf6a7ea059ca50a813449061ab87848cf1a13eafdf33b2c"},
      {"path": "chat_template.jinja", "role": "template", "capability": "text-generation", "need": "required", "retention": "retained", "size_bytes": 13, "sha256": "52ed09e8448c395a40c52b4d91dc1818070d481a6afd2354b2653956dbf2dfc5"}
    ]
  },
  "capabilities": ["text-generation"],
  "runtime": {"name": "transformers", "version": "4.55.2", "os": "any", "arch": "any", "artifact": {"retention": "named", "locator": "transformers==4.55.2"}},
  "rights": {"status": "matched", "license_id": "apache-2.0"}
}"#,
    )
    .unwrap();
    let no_observation = binary(&[
        "readiness",
        "--recipe",
        recipe.to_str().unwrap(),
        "--path",
        model.to_str().unwrap(),
        "--evidence-log",
        "unused.log",
    ]);
    assert!(!no_observation.status.success());
    let error: serde_json::Value = serde_json::from_slice(&no_observation.stderr).unwrap();
    assert_eq!(error["error"]["code"], "missing_evidence_digest");
    let before = fs::read_dir(&model).unwrap().count();
    let json = binary(&[
        "readiness",
        "--recipe",
        recipe.to_str().unwrap(),
        "--path",
        model.to_str().unwrap(),
    ]);
    assert!(json.status.success(), "{json:?}");
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["mode"], "offline-preflight");
    assert_eq!(value["offline_readiness"], "untested");
    assert_eq!(value["integrity"], "matched");
    assert_eq!(value["runtime_retention"], "named");
    assert_eq!(value["network_contact"], false);
    assert_eq!(value["executed"], false);
    assert_eq!(value["vault_mutated"], false);
    assert_eq!(value["transfer_authorized"], false);
    let text = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .env("MODELPREPPER_TEXT", "1")
        .args([
            "readiness",
            "--full-hash",
            "--recipe",
            recipe.to_str().unwrap(),
            "--path",
            model.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(text.status.success(), "{text:?}");
    let body = String::from_utf8(text.stdout).unwrap();
    for needle in ["untested", "matched", "named", "declared_matched", "next:"] {
        assert!(body.contains(needle), "{needle} missing from {body}");
    }
    assert_eq!(fs::read_dir(&model).unwrap().count(), before);
    let absent = dir.path().join("absent");
    let missing = binary(&[
        "readiness",
        "--recipe",
        recipe.to_str().unwrap(),
        "--path",
        absent.to_str().unwrap(),
    ]);
    assert!(missing.status.success(), "{missing:?}");
    let missing: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing["availability"], "unavailable");
    assert!(!absent.exists());
    let kit = dir.path().join("runtime kit");
    let inspect_kit = || {
        binary(&[
            "readiness",
            "--recipe",
            recipe.to_str().unwrap(),
            "--path",
            model.to_str().unwrap(),
            "--runtime-root",
            kit.to_str().unwrap(),
        ])
    };
    let named = inspect_kit();
    assert!(!named.status.success());
    assert!(!kit.exists());
    fs::create_dir(&kit).unwrap();
    fs::write(kit.join("runtime.bin"), b"weights").unwrap();
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&recipe).unwrap()).unwrap();
    document["runtime"]["artifact"] = serde_json::json!({
        "retention": "retained", "locator": "runtime.bin", "size_bytes": 7,
        "sha256": document["model"]["files"][2]["sha256"]
    });
    fs::write(&recipe, serde_json::to_vec(&document).unwrap()).unwrap();
    let result = inspect_kit();
    assert!(result.status.success(), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["runtime_retention"], "retained");
    assert_eq!(report["capabilities"][0]["integrity"], "matched");
    assert_eq!(report["diagnostics"], serde_json::json!([]));
    assert_eq!(report["executed"], false);
    assert!(!model.join("runtime.bin").exists());

    fs::write(kit.join("runtime.bin"), b"changed").unwrap();
    fs::remove_file(model.join("chat_template.jinja")).unwrap();
    let result = inspect_kit();
    assert!(result.status.success(), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let diagnostics = report["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0]["scope"], "runtime");
    assert_eq!(diagnostics[0]["path"], "runtime.bin");
    assert!(diagnostics[0]["capability"].is_null());
    assert_eq!(diagnostics[0]["reason"], "hash_mismatch");
    assert!(
        diagnostics[0]["action"]
            .as_str()
            .unwrap()
            .contains("restore")
    );
    assert_eq!(diagnostics[1]["scope"], "model");
    assert_eq!(diagnostics[1]["path"], "chat_template.jinja");
    assert_eq!(diagnostics[1]["capability"], "text-generation");
    assert_eq!(diagnostics[1]["need"], "required");
    assert_eq!(diagnostics[1]["reason"], "missing");
    assert_eq!(report["executed"], false);
    assert_eq!(report["network_contact"], false);
    assert!(!model.join("chat_template.jinja").exists());
}

#[test]
fn selecting_files_requires_the_gguf_profile_and_stays_unauthorized() {
    let rejected = binary(&[
        "plan",
        "--config",
        "examples/config.toml",
        "--inventory",
        "tests/fixtures/inventory.json",
        "--available-bytes",
        "500000000000",
        "--select",
        "model.safetensors",
    ]);
    assert!(!rejected.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&rejected.stderr).unwrap()["error"]["code"],
        "invalid_usage"
    );
    // propose checks its file choice before it opens a vault or contacts a publisher.
    for choice in [
        vec!["--select", "model-Q4_K_M.gguf"],
        vec!["--profile", "selected-gguf-v1"],
        vec!["--profile", "selected-gguf-v1", "--select", "../model.gguf"],
    ] {
        let mut args = vec![
            "propose",
            "--config",
            "examples/config.toml",
            "--repo",
            "example/model",
        ];
        args.extend(choice);
        let refused = binary(&args);
        assert_eq!(refused.status.code(), Some(1), "{args:?}");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&refused.stderr).unwrap()["error"]["code"],
            "invalid_usage",
            "{args:?}"
        );
    }
    let unknown = binary(&[
        "propose",
        "--config",
        "examples/config.toml",
        "--repo",
        "example/model",
        "--profile",
        "whole-repo-v1",
    ]);
    assert_eq!(unknown.status.code(), Some(2));
    let dir = TempDir::new().unwrap();
    let mut config =
        modelprepper::Config::default_for(dir.path().join("catalog"), dir.path().join("models"));
    config.files.profile = "selected-gguf-v1".into();
    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
    let inventory = dir.path().join("inventory.json");
    fs::write(
        &inventory,
        r#"{
  "schema_version": 1,
  "source": {
    "endpoint": "https://huggingface.co",
    "repo_type": "model",
    "repo_id": "example/gguf",
    "requested_revision": "main",
    "resolved_revision": "0123456789abcdef0123456789abcdef01234567",
    "gated": false,
    "private": false
  },
  "complete": true,
  "layout": "gguf-v1",
  "license": {"license_id": "", "status": "unreviewed", "paths": []},
  "files": [
    {"path": "a-Q4_K_M.gguf", "size_bytes": 3, "upstream_hash": {"algorithm": "sha256", "value": "abababababababababababababababababababababababababababababababab"}, "role": "weight", "required": true},
    {"path": "b-Q8_0.gguf", "size_bytes": 4, "upstream_hash": {"algorithm": "sha256", "value": "abababababababababababababababababababababababababababababababab"}, "role": "weight", "required": true}
  ]
}"#,
    )
    .unwrap();
    let selected = binary(&[
        "plan",
        "--config",
        config_path.to_str().unwrap(),
        "--inventory",
        inventory.to_str().unwrap(),
        "--available-bytes",
        "100",
        "--select",
        "a-Q4_K_M.gguf",
    ]);
    assert!(selected.status.success(), "{selected:?}");
    let plan: serde_json::Value = serde_json::from_slice(&selected.stdout).unwrap();
    assert_eq!(plan["payload_bytes"], 3);
    assert_eq!(plan["representation"], "derivative");
    assert_eq!(plan["transfer_authorized"], false);
    assert_eq!(plan["quantization_label"], "Q4_K_M");
}

#[test]
fn budget_and_kit_compare_pinned_sizes_without_rewriting_or_reserving() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(
        &config,
        toml::to_string(&modelprepper::Config::default_for(
            dir.path().join("catalog"),
            dir.path().join("models"),
        ))
        .unwrap(),
    )
    .unwrap();
    let inventory: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    let request = dir.path().join("budget.json");
    fs::write(
        &request,
        serde_json::json!({
            "schema_version": 1,
            "candidates": [{
                "name": "fixture",
                "representation": "original",
                "inventory": inventory
            }]
        })
        .to_string(),
    )
    .unwrap();
    let before = fs::read(&request).unwrap();
    let budget = binary(&[
        "budget",
        "--config",
        config.to_str().unwrap(),
        "--request",
        request.to_str().unwrap(),
    ]);
    assert!(budget.status.success(), "{budget:?}");
    let body: serde_json::Value = serde_json::from_slice(&budget.stdout).unwrap();
    assert_eq!(body["rows"][0]["required_bytes"], 5504);
    assert_eq!(body["transfer_authorized"], false);
    assert_eq!(body["workspace_bytes"], serde_json::Value::Null);
    assert_eq!(body["rewritten"], false);
    assert_eq!(fs::read(&request).unwrap(), before);
    let unknown = dir.path().join("unknown.json");
    fs::write(&unknown, "{\"schema_version\":2}\n").unwrap();
    let unknown_before = fs::read(&unknown).unwrap();
    let reported = binary(&[
        "budget",
        "--config",
        config.to_str().unwrap(),
        "--request",
        unknown.to_str().unwrap(),
    ]);
    assert!(reported.status.success(), "{reported:?}");
    let reported: serde_json::Value = serde_json::from_slice(&reported.stdout).unwrap();
    assert_eq!(reported["supported"], false);
    assert_eq!(
        reported["blockers"],
        serde_json::json!(["unsupported_schema"])
    );
    assert_eq!(fs::read(&unknown).unwrap(), unknown_before);

    let kit = dir.path().join("kit.toml");
    fs::write(
        &kit,
        "schema_version = 1\nhardware_tier = \"a note\"\n\n[[text]]\nrepo_id = \"example/model\"\nrevision = \"unpinned\"\nrepresentation = \"original\"\n",
    )
    .unwrap();
    let kit_before = fs::read(&kit).unwrap();
    let kit_out = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .env("MODELPREPPER_TEXT", "1")
        .args([
            "kit",
            "--config",
            config.to_str().unwrap(),
            "--kit",
            kit.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(kit_out.status.success(), "{kit_out:?}");
    let text = String::from_utf8(kit_out.stdout).unwrap();
    assert!(text.contains("empty"), "{text}");
    assert!(text.contains("recommendation"), "{text}");
    assert!(text.contains("unpinned"), "{text}");
    assert_eq!(fs::read(&kit).unwrap(), kit_before);
    let stale = dir.path().join("stale.toml");
    fs::write(&stale, "schema_version = 2\n").unwrap();
    let stale_before = fs::read(&stale).unwrap();
    let stale_out = binary(&[
        "kit",
        "--config",
        config.to_str().unwrap(),
        "--kit",
        stale.to_str().unwrap(),
    ]);
    assert!(stale_out.status.success(), "{stale_out:?}");
    let stale_body: serde_json::Value = serde_json::from_slice(&stale_out.stdout).unwrap();
    assert_eq!(stale_body["supported"], false);
    assert_eq!(stale_body["network_contact"], false);
    assert_eq!(stale_body["vault_mutated"], false);
    assert_eq!(fs::read(&stale).unwrap(), stale_before);
}

#[test]
fn an_empty_watch_stays_offline_without_a_vault() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(
        &config,
        toml::to_string(&modelprepper::Config::default_for(
            "catalog".into(),
            "models".into(),
        ))
        .unwrap(),
    )
    .unwrap();
    let json = binary(&[
        "watch",
        "--config",
        config.to_str().unwrap(),
        "--stage",
        "stage",
    ]);
    assert!(json.status.success(), "{json:?}");
    assert!(json.stderr.is_empty());
    let events = binary(&[
        "watch",
        "--config",
        config.to_str().unwrap(),
        "--journal-events",
        "--json",
        "--quiet",
    ]);
    assert!(events.status.success());
    assert_eq!(
        String::from_utf8(events.stderr)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "modelprepper-watch-v1 started",
            "modelprepper-watch-v1 empty"
        ]
    );
    let bad = binary(&[
        "watch",
        "--config",
        dir.path().join("missing").to_str().unwrap(),
        "--journal-events",
        "--json",
    ]);
    assert!(!bad.status.success());
    let stderr = String::from_utf8(bad.stderr).unwrap();
    assert!(stderr.contains("modelprepper-watch-v1 failed"));
    assert!(!stderr.contains("succeeded"));
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(body["status"], "watched");
    assert_eq!(body["transfer_authorized"], false);
    assert!(body["workspace_bytes"].is_null());
    assert_eq!(body["charged_bytes"], 0);
    assert_eq!(body["entries"].as_array().unwrap().len(), 0);
    assert!(!dir.path().join("catalog").exists());
    let text = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .env("MODELPREPPER_TEXT", "1")
        .args([
            "watch",
            "--config",
            config.to_str().unwrap(),
            "--stage",
            "stage",
        ])
        .output()
        .unwrap();
    assert!(text.status.success(), "{text:?}");
    let rendered = String::from_utf8(text.stdout).unwrap();
    for needle in ["watched", "nothing fetched", "next:"] {
        assert!(
            rendered.contains(needle),
            "{needle} missing from {rendered}"
        );
    }
}

#[test]
fn getting_started_offline_commands_use_shipped_examples() {
    let doc = fs::read_to_string("docs/getting-started.md").unwrap();
    let mut ran = Vec::new();
    for line in doc.lines() {
        let Some(command) = line.strip_prefix("cargo run --locked --release -- ") else {
            continue;
        };
        let skip = command.contains('<')
            || command.contains('~')
            || command.contains("config.local.toml")
            || command.starts_with("resolve ")
            || command.starts_with("verify-local ")
            || command.starts_with("adopt ");
        if skip {
            continue;
        }
        let args: Vec<&str> = command.split_whitespace().collect();
        let output = binary(&args);
        assert!(
            output.status.success(),
            "{command}\nstdout {}\nstderr {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        ran.push(command);
    }
    assert_eq!(
        ran,
        vec![
            "plan --config examples/config.toml --inventory tests/fixtures/inventory.json --available-bytes 500000000000",
            "budget --config examples/config.toml --request examples/budget.json",
            "kit --config examples/config.toml --kit examples/kit.toml",
            "readiness --recipe examples/recipe.json --path examples/readiness",
            "collection preview --file examples/collection.toml",
        ]
    );
    for (command, needle) in [
        ("budget", "examples/budget.json"),
        ("readiness", "examples/recipe.json"),
    ] {
        let text = String::from_utf8(binary(&[command, "--help"]).stdout).unwrap();
        assert!(text.contains(needle), "{text}");
        for line in text.lines() {
            assert!(
                line.chars().count() <= 80,
                "wide {command} help line: {line}"
            );
        }
    }
}

#[test]
fn update_from_source_checkout_reports_cargo_rebuild_guidance_offline() {
    let json = binary(&["update", "--check"]);
    assert!(json.status.success(), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(body["status"], "source_checkout");
    assert_eq!(body["network_contact"], false);
    assert_eq!(body["updated"], false);
    assert!(
        body["guidance"]
            .as_str()
            .unwrap()
            .contains("cargo build --locked --release")
    );
    let text = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .env("MODELPREPPER_TEXT", "1")
        .args(["update", "--check"])
        .output()
        .unwrap();
    assert!(text.status.success(), "{text:?}");
    let rendered = String::from_utf8(text.stdout).unwrap();
    assert!(rendered.contains("source_checkout"), "{rendered}");
    assert!(
        rendered.contains("cargo build --locked --release"),
        "{rendered}"
    );
}

#[test]
fn bare_invocation_reports_a_missing_command_without_embedding_help() {
    for args in [vec![], vec!["--quiet"], vec!["--json"]] {
        let output = binary(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "invalid_usage");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("requires a subcommand"), "{message}");
        assert!(!message.contains("Keep verified copies"), "{message}");
        assert!(!message.contains("First run:"), "{message}");
    }
}

#[test]
fn every_command_help_separates_global_options_after_local_options() {
    use clap::CommandFactory;
    fn check(command: &clap::Command, path: &[String]) {
        let mut args = path.to_vec();
        args.push("--help".into());
        let refs: Vec<_> = args.iter().map(String::as_str).collect();
        let output = binary(&refs);
        assert!(output.status.success(), "{args:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let globals = text.find("Global options:").expect(&text);
        if let Some(options) = text.find("Options:") {
            assert!(options < globals, "{text}");
        }
        for flag in ["--pretty", "--json", "--quiet", "--color"] {
            assert!(text[globals..].contains(flag), "{text}");
            assert!(!text[..globals].contains(flag), "{text}");
        }
        let help = text.find("-h, --help").expect(&text);
        assert!(help > text.find("--color").unwrap(), "{text}");
        let mut short_args = path.to_vec();
        short_args.push("-h".into());
        let refs: Vec<_> = short_args.iter().map(String::as_str).collect();
        assert_eq!(binary(&refs).stdout.as_slice(), text.as_bytes(), "{path:?}");
        for child in command.get_subcommands().filter(|c| c.get_name() != "help") {
            let mut child_path = path.to_vec();
            child_path.push(child.get_name().to_owned());
            check(child, &child_path);
        }
    }
    let mut command = Cli::command();
    command.build();
    check(&command, &[]);
    for args in [
        vec![
            "--json", "--quiet", "--pretty", "--color", "never", "status", "--config", "x",
        ],
        vec![
            "status", "--config", "x", "--json", "--quiet", "--pretty", "--color", "never",
        ],
    ] {
        let cli = Cli::try_parse_from(std::iter::once("modelprepper").chain(args)).unwrap();
        assert!(cli.json && cli.quiet && cli.pretty);
        assert!(matches!(cli.color, ColorMode::Never));
    }

    // `proposals list` without --config reads the standard location like every
    // other command, and a missing config names the next step.
    let absent = tempfile::tempdir().unwrap();
    let missing_cfg = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .args(["proposals", "list"])
        .env("MODELPREPPER_CONFIG", absent.path().join("config.toml"))
        .output()
        .unwrap();
    assert!(!missing_cfg.status.success());
    let err: serde_json::Value = serde_json::from_slice(&missing_cfg.stderr).unwrap();
    assert_eq!(err["error"]["code"], "config_not_found");

    // `kit` rejects directory and missing evidence paths safely without reading outside kit_dir.
    let kit_dir = tempfile::tempdir().unwrap();
    fs::create_dir(kit_dir.path().join("as-dir")).unwrap();
    let kit_file = kit_dir.path().join("kit.toml");
    fs::write(
        &kit_file,
        "schema_version = 1\n\n[[text]]\nrepo_id = \"example/a\"\nrevision = \"0123456789abcdef0123456789abcdef01234567\"\nrepresentation = \"original\"\nevidence = \"as-dir\"\n\n[[coding]]\nrepo_id = \"example/b\"\nrevision = \"0123456789abcdef0123456789abcdef01234567\"\nrepresentation = \"original\"\nevidence = \"missing.json\"\n",
    )
    .unwrap();
    let kit_out = binary(&[
        "kit",
        "--config",
        "examples/config.toml",
        "--kit",
        kit_file.to_str().unwrap(),
    ]);
    assert!(kit_out.status.success());
    let kit_json: serde_json::Value = serde_json::from_slice(&kit_out.stdout).unwrap();
    assert_eq!(kit_json["supported"], true);
}

#[test]
fn network_route_is_visible_without_disclosing_the_endpoint_or_contacting_it() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("config.toml");
    let config = modelprepper::Config::default_for("catalog".into(), "models".into());
    let original = toml::to_string(&config).unwrap();
    fs::write(&path, &original).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .args(args)
            .env("MODELPREPPER_CONFIG", &path)
            .env("HTTPS_PROXY", "http://private:secret@localhost")
            .output()
            .unwrap()
    };
    let initialized = run(&["init"]);
    assert!(initialized.status.success(), "{initialized:?}");
    let report: serde_json::Value = serde_json::from_slice(&initialized.stdout).unwrap();
    assert_eq!(report["network_route"], "blocked");
    let preview = run(&[
        "add",
        "https://huggingface.co/example/model/",
        "--revision",
        "branch/test",
        "--select",
        "folder/small.gguf",
    ]);
    assert!(preview.status.success(), "{preview:?}");
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["status"], "add_preview");
    assert_eq!(plan["network_route"], "blocked");
    assert_eq!(plan["repo_id"], "example/model");
    assert_eq!(plan["requested_revision"], "branch/test");
    assert_eq!(plan["profile"], "selected-gguf-v1");
    assert_eq!(plan["select"], serde_json::json!(["folder/small.gguf"]));
    assert_eq!(plan["destination"], report["volumes"][0]["path"]);
    assert_eq!(plan["network_contact"], false);
    assert_eq!(plan["transfer_authorized"], false);
    for key in ["workspace_bytes", "payload_bytes"] {
        assert_eq!(plan.get(key), Some(&serde_json::Value::Null));
    }
    assert!(!plan.to_string().contains("secret"));
    for args in [
        &["add", "example/model", "--review"][..],
        &["resolve", "--repo", "example/model"][..],
        &["verify-local", "--repo", "example/model", "--path", "."],
        &["update", "--check"],
    ] {
        let refused = run(args);
        assert!(!refused.status.success());
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&refused.stdout),
            String::from_utf8_lossy(&refused.stderr)
        );
        assert!(output.contains("invalid_proxy"), "{output}");
        assert!(!output.contains("secret"));
    }
    let routed = format!("{original}\n[network]\nproxy = 'socks5h://private.invalid:9050'\n");
    let parsed = modelprepper::Config::parse(&routed).unwrap();
    assert_eq!(
        parsed.canonical_bytes().unwrap(),
        config.canonical_bytes().unwrap()
    );
    fs::write(&path, routed).unwrap();
    for command in ["status", "settings"] {
        let output = run(&[command]);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("socks5h"));
        assert!(!text.contains("private.invalid"));
        assert!(!text.contains("secret"));
    }
}

#[test]
fn add_validates_the_request_offline_and_leaves_reviews_empty() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().canonicalize().unwrap().join("config.toml");
    let path = config.to_str().unwrap();
    let vault = modelprepper::Config::default_for("catalog".into(), "models".into());
    fs::write(
        &config,
        format!(
            "{}\n[network]\nproxy = 'socks5h://private.invalid:9050'\n",
            toml::to_string(&vault).unwrap()
        ),
    )
    .unwrap();
    assert!(binary(&["init", "--config", path]).status.success());
    let list = || binary(&["proposals", "--config", path, "list"]);
    let before = list();
    assert!(before.status.success());
    for (args, reason) in [
        (&["https://example.org/org/model"][..], "invalid_repo"),
        (&["org/model", "--revision", "../bad"], "invalid_revision"),
        (&["org/model", "--select", "notes.txt"], "invalid_usage"),
    ] {
        let result = binary(&[&["add", "--config", path][..], args].concat());
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
    }
    let cli = Cli::try_parse_from(["modelprepper", "add", "org/model", "--config", path]).unwrap();
    let view = View {
        text: true,
        columns: 40,
        ..View::piped()
    };
    let CommandOutput::Text { body, ok } = execute_in(cli, view).unwrap() else {
        panic!()
    };
    assert!(ok);
    assert!(
        body.lines().all(|line| line.chars().count() <= 40),
        "{body}"
    );
    for word in [
        "org/model",
        "socks5h",
        "publisher-safetensors-v1",
        "--review",
    ] {
        assert!(body.contains(word), "{body}");
    }
    assert!(!body.contains("private.invalid"));
    assert_eq!(list().stdout, before.stdout);
}

#[test]
fn offline_setup_previews_then_creates_an_empty_vault_without_a_grant() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let config = home.join("private").join("config.toml");
    let root = home.join("ModelPrepper");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("MODELPREPPER_CONFIG", &config)
            .args(["--json", "setup", "--reserve", "1MB"])
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&[]);
    assert!(output.status.success(), "{output:?}");
    let preview: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(preview["status"], "setup_preview");
    assert_eq!(preview["transfer_authorized"], false);
    assert!(preview["vault_id"].is_null());
    assert!(preview["workspace_bytes"].is_null());
    assert!(
        preview["budget_bytes"].as_u64().unwrap()
            <= (preview["available_bytes"].as_u64().unwrap() - 1_000_000) / 2
    );
    for (args, code) in [
        (vec!["--yes"], "budget_required"),
        (vec!["--budget", "0", "--yes"], "insufficient_space"),
        (vec!["--budget", "900PB", "--yes"], "insufficient_space"),
        (vec!["--budget", "unlimited", "--yes"], "invalid_size"),
    ] {
        let out = run(&args);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(code),
            "{out:?}"
        );
    }
    assert!(!root.exists());
    assert!(!config.parent().unwrap().exists());
    let output = run(&["--budget", "4MiB", "--yes"]);
    assert!(output.status.success(), "{output:?}");
    let created: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(created["status"], "vault_created");
    assert_eq!(created["budget_bytes"], 4 * 1024 * 1024);
    assert_eq!(created["reserve_bytes"], 1_000_000);
    assert_eq!(created["transfer_authorized"], false);
    assert!(root.join("catalog/catalog.sqlite3").is_file());
    assert!(root.join("models/.modelprepper-volume.json").is_file());
    assert!(!root.join("modelprepper-stage").exists());
    let original = fs::read_to_string(&config).unwrap();
    let saved = modelprepper::Config::parse(&original).unwrap();
    assert_eq!(saved.storage.max_stored_bytes, 4 * 1024 * 1024);
    assert_eq!(saved.storage.min_free_bytes, 1_000_000);
    assert!(saved.watches.is_empty());
    let status = modelprepper::vault::status(&saved).unwrap();
    assert_eq!(created["vault_id"], status.vault_id);
    assert!(status.preserved.is_empty());
    assert!(!run(&["--budget", "3MB", "--yes"]).status.success());
    assert_eq!(fs::read_to_string(config).unwrap(), original);
}

#[test]
fn setup_refuses_conflicts_and_uses_the_selected_folder() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let folder = base.join("existing");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("mine"), "keep").unwrap();
    let run = |root: &str, config: &str, yes: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
        command
            .current_dir(&base)
            .env("MODELPREPPER_TEXT", "1")
            .args([
                "setup",
                "--root",
                root,
                "--config",
                config,
                "--reserve",
                "1MB",
                "--budget",
                "2MB",
            ]);
        if yes {
            command.arg("--yes");
        }
        command.output().unwrap()
    };
    for (root, output) in [
        ("existing", "test.toml"),
        ("existing/mine", "test.toml"),
        ("missing/sub", "test.toml"),
        ("new", "new/private.toml"),
        ("../escape", "test.toml"),
    ] {
        assert!(!run(root, output, true).status.success());
        assert!(!base.join("test.toml").exists());
    }
    assert_eq!(fs::read_to_string(folder.join("mine")).unwrap(), "keep");
    let preview = run("new", "test.toml", false);
    let text = String::from_utf8(preview.stdout).unwrap();
    assert!(
        text.contains("no files written") && text.contains("--budget 2MB --yes"),
        "{text}"
    );
    assert!(!base.join("new").exists());
    assert!(run("new", "test.toml", true).status.success());
    assert!(base.join("new/catalog/catalog.sqlite3").is_file());
}

#[cfg(unix)]
#[test]
fn setup_never_follows_redirected_roots_or_config_parents() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let target = base.join("target");
    fs::create_dir(&target).unwrap();
    let redirect = base.join("redirect");
    std::os::unix::fs::symlink(&target, &redirect).unwrap();
    for (config, root) in [
        (base.join("config.toml"), redirect.clone()),
        (redirect.join("config.toml"), base.join("vault")),
    ] {
        let error =
            modelprepper::vault::setup(&config, Some(&root), Some("2MB"), Some("1MB"), true)
                .err()
                .unwrap();
        assert_eq!(error.code, "unsafe_vault_path");
    }
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
}

#[test]
fn default_setup_has_a_runnable_confirmation_on_a_short_terminal() {
    let temp = TempDir::new().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("MODELPREPPER_CONFIG", home.join("config.toml"))
            .env("MODELPREPPER_TEXT", "1")
            .env("COLUMNS", "50")
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&["setup", "--budget", "2MB"]);
    if !output.status.success() {
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("insufficient_space"),
            "{output:?}"
        );
        assert!(!home.join("config.toml").exists());
        assert!(fs4::available_space(&home).unwrap() < 20_010_000_000);
    } else {
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.lines().count() <= 15 && text.lines().all(|l| l.chars().count() <= 50),
            "{text}"
        );
        let command = text.lines().last().unwrap();
        assert_eq!(command, "modelprepper setup --budget 2MB --yes");
        assert!(!home.join("config.toml").exists());
        let result = run(&command.split_whitespace().skip(1).collect::<Vec<_>>());
        assert!(result.status.success(), "{result:?}");
        assert!(home.join("config.toml").is_file());
    }
}

#[test]
fn setup_in_a_small_terminal_keeps_the_budget_and_next_step_intact() {
    let temp = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(temp.path())
        .env("MODELPREPPER_TEXT", "1")
        .env("COLUMNS", "40")
        .args([
            "setup",
            "--root",
            "test",
            "--config",
            "new.toml",
            "--reserve",
            "1MB",
            "--budget",
            "1048577",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    for phrase in ["--root", "--config", "--reserve", "--budget 1048577 --yes"] {
        assert!(text.contains(phrase), "{text}");
    }
    assert!(text.lines().all(|l| l.chars().count() <= 40), "{text}");
    assert!(!text.contains("modelprepper setup --budget"));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    let hint = modelprepper::cli::setup_error_text(
        &modelprepper::Error::new("insufficient_space", "low space"),
        false,
        40,
    );
    assert!(
        hint.contains("--reserve") && !hint.contains("status"),
        "{hint}"
    );
    let piped = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .env("MODELPREPPER_CONFIG", temp.path().join("absent.toml"))
        .output()
        .unwrap();
    assert!(!piped.status.success());
    assert!(!String::from_utf8_lossy(&piped.stdout).contains("setup_preview"));
}

#[test]
fn tool_guides_work_without_a_vault_and_tool_restore_requires_its_own_preview() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let config = root.join("config.toml");
    let cfg = config.to_str().unwrap();
    let text = |args: &[&str]| {
        let cli = Cli::try_parse_from(std::iter::once("modelprepper").chain(args.iter().copied()))
            .unwrap();
        let CommandOutput::Text { body, ok } = execute_in(
            cli,
            View {
                text: true,
                columns: 32,
                ..View::piped()
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(ok);
        body
    };
    let json = |args: &[&str]| -> serde_json::Value {
        let out = binary(args);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let all = json(&["tool-guide", "--json"]);
    assert_eq!(all["network_contact"], false);
    let topics = [
        "run",
        "agent",
        "coding",
        "documents",
        "transcribe",
        "vision",
        "modify",
        "recover",
    ];
    assert_eq!(all["guides"].as_array().unwrap().len(), topics.len());
    for topic in topics {
        let only = json(&["tool-guide", topic]);
        assert_eq!(only["guides"].as_array().unwrap().len(), 1);
        let guide = &only["guides"][0];
        assert_eq!(guide["id"], topic);
        assert!(all["guides"].as_array().unwrap().contains(guide));
        assert!(
            guide["sources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|url| url.as_str().unwrap().starts_with("https://"))
        );
        let rendered = text(&["tool-guide", topic]);
        for key in ["test", "fallback"] {
            assert!(rendered.contains(guide[key].as_str().unwrap()));
        }
    }
    assert!(!binary(&["tool-guide", "unknown"]).status.success());
    let optional = json(&["tool-guide", "security-research", "--json"]);
    assert_eq!(optional["network_contact"], false);
    assert_eq!(optional["guides"].as_array().unwrap().len(), 1);
    assert_eq!(optional["guides"][0]["id"], "security-research");
    assert!(!all.to_string().contains("Decepticon"));
    let rendered = text(&["tool-guide", "security-research"]);
    for value in [
        "data only",
        "Unsigned annotated tag 0776f78ef2f01f8bdff5574b28061fd0a6ac346f",
        "d839e0ab97f554c7b8ad0b16173def499bd24d5f",
        "Apache-2.0",
        "74a1b4f3a7a3eaf7d284275c223cfc7d16a08a03e0775351daf0a246a6a4791d",
        "proves no custody",
    ] {
        assert!(rendered.contains(value));
        assert!(optional.to_string().contains(value));
    }
    let source = root.join("runtime");
    let parent = root.join("restored files");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::write(source.join("README.txt"), b"test").unwrap();
    let mut config_data = modelprepper::Config::default_for("catalog".into(), "models".into());
    config_data.storage.min_free_bytes = 1_000_000;
    fs::write(&config, toml::to_string(&config_data).unwrap()).unwrap();
    json(&["init", "--config", cfg]);
    let mut keep = vec![
        "keep-tools",
        "--config",
        cfg,
        "--name",
        "local-agent",
        "--path",
        source.to_str().unwrap(),
    ];
    let preview = json(&keep);
    assert!(text(&keep).contains(source.to_str().unwrap()));
    keep.extend(["--confirm", preview["preview"].as_str().unwrap()]);
    let kept = json(&keep);
    assert!(text(&keep).contains("restore-tools"));
    fs::remove_file(source.join("README.txt")).unwrap();
    let mut restore = vec![
        "restore-tools",
        "--config",
        cfg,
        "--plan",
        kept["plan_id"].as_str().unwrap(),
        "--parent",
        parent.to_str().unwrap(),
    ];
    let proposed = json(&restore);
    let output = std::path::Path::new(proposed["destination"].as_str().unwrap());
    assert_ne!(preview["preview"], proposed["preview"]);
    assert!(text(&restore).contains(output.to_str().unwrap()));
    assert!(!output.exists());
    restore.extend(["--confirm", proposed["preview"].as_str().unwrap()]);
    assert!(text(&restore).contains("Tool files restored"));
    assert_eq!(fs::read(output.join("README.txt")).unwrap(), b"test");
    assert!(!binary(&restore).status.success());
}

#[test]
fn link_tools_and_tool_links_separate_saved_verified_and_tested_in_cli() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let config = root.join("config.toml");
    let cfg = config.to_str().unwrap();
    let mut config_data = modelprepper::Config::default_for("catalog".into(), "models".into());
    config_data.storage.min_free_bytes = 1_000_000;
    fs::write(&config, toml::to_string(&config_data).unwrap()).unwrap();

    let json = |args: &[&str]| -> serde_json::Value {
        let out = binary(args);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };

    json(&["init", "--config", cfg]);

    let model_src = root.join("model-src");
    fs::create_dir(&model_src).unwrap();
    fs::write(model_src.join("weights.gguf"), b"model-bytes").unwrap();
    let model = json(&[
        "import",
        "--config",
        cfg,
        "--repo",
        "example/small-gguf",
        "--revision",
        "0123456789abcdef0123456789abcdef01234567",
        "--volume",
        "primary",
        "--path",
        model_src.to_str().unwrap(),
    ]);
    let model_id = model["plan_id"].as_str().unwrap();

    let tool_src = root.join("tool-src");
    fs::create_dir(&tool_src).unwrap();
    fs::write(tool_src.join("runtime.bin"), b"runtime-bytes").unwrap();
    let preview = json(&[
        "keep-tools",
        "--config",
        cfg,
        "--name",
        "cpu-runner",
        "--path",
        tool_src.to_str().unwrap(),
    ]);
    let kept = json(&[
        "keep-tools",
        "--config",
        cfg,
        "--name",
        "cpu-runner",
        "--path",
        tool_src.to_str().unwrap(),
        "--confirm",
        preview["preview"].as_str().unwrap(),
    ]);
    let tool_id = kept["plan_id"].as_str().unwrap();

    let gaps = json(&["tool-links", "--config", cfg, "--verify"]);
    assert_eq!(gaps["unlinked_models"][0]["plan_id"], model_id);
    assert_eq!(gaps["unlinked_tool_sets"][0]["plan_id"], tool_id);
    assert!(gaps["all_verified"].is_null());
    for (id, present, absent) in [
        (model_id, "unlinked_models", "unlinked_tool_sets"),
        (tool_id, "unlinked_tool_sets", "unlinked_models"),
    ] {
        let filtered = json(&["tool-links", "--config", cfg, "--plan", id]);
        assert_eq!(filtered[present][0]["plan_id"], id);
        assert_eq!(filtered[absent], serde_json::json!([]));
    }
    let linked = json(&[
        "link-tools",
        "--config",
        cfg,
        "--plan",
        model_id,
        "--tools",
        tool_id,
        "--note",
        "Offline CPU runner",
    ]);
    assert_eq!(linked["action"], "linked");
    assert_eq!(linked["saved"], true);
    assert_eq!(linked["verified"], false);
    assert_eq!(linked["tested"], "untested");

    let verified = json(&[
        "tool-links",
        "--config",
        cfg,
        "--plan",
        model_id,
        "--verify",
    ]);
    assert_eq!(verified["all_verified"], true);
    assert_eq!(verified["links"][0]["model"]["verification"], "verified");
    assert_eq!(verified["links"][0]["tools"]["verification"], "verified");
    assert_eq!(verified["links"][0]["tested"], "untested");
    assert_eq!(verified["unlinked_models"], serde_json::json!([]));
    assert_eq!(verified["unlinked_tool_sets"], serde_json::json!([]));

    // Tamper with the saved tool file and confirm --verify exits nonzero.
    let tool_rev = verified["links"][0]["tools"]["resolved_revision"]
        .as_str()
        .unwrap();
    fs::write(
        root.join("models/preserved/local-tools/cpu-runner")
            .join(tool_rev)
            .join("runtime.bin"),
        b"corrupt",
    )
    .unwrap();
    let failed = binary(&[
        "tool-links",
        "--config",
        cfg,
        "--plan",
        model_id,
        "--verify",
        "--json",
    ]);
    assert!(!failed.status.success());
    let report: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(report["all_verified"], false);
    assert_eq!(report["links"][0]["model"]["verification"], "verified");
    assert_eq!(report["links"][0]["tools"]["verification"], "damaged");

    let unlinked = json(&[
        "link-tools",
        "--config",
        cfg,
        "--plan",
        model_id,
        "--tools",
        tool_id,
        "--remove",
    ]);
    assert_eq!(unlinked["action"], "unlinked");

    // Protect and unprotect the preserved model via CLI (JSON and text).
    let protected = json(&[
        "protect",
        "--config",
        cfg,
        "--plan",
        model_id,
        "--reason",
        "Primary offline baseline",
    ]);
    assert_eq!(protected["action"], "protected");
    assert_eq!(protected["sidecar_synced"], true);
    let listed = json(&["protected", "--config", cfg]);
    assert_eq!(listed["protected"].as_array().unwrap().len(), 1);
    assert_eq!(listed["protected"][0]["plan_id"], model_id);
    let unprotected = json(&["protect", "--config", cfg, "--plan", model_id, "--remove"]);
    assert_eq!(unprotected["action"], "unprotected");
    assert!(
        json(&["protected", "--config", cfg])["protected"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Offline starter list works both with a vault and without a vault,
    // and never contacts a publisher or authorizes a transfer.
    let starter = json(&["add", "--starter", "--config", cfg]);
    assert_eq!(starter["status"], "starter_preview");
    assert_eq!(starter["publisher_host"], "huggingface.co");
    assert_eq!(starter["network_contact"], false);
    assert_eq!(starter["transfer_authorized"], false);
    assert_eq!(starter["entries"].as_array().unwrap().len(), 3);
    assert!(starter["available_disk_bytes"].as_u64().is_some());

    let missing_cfg = root.join("no-vault.toml");
    let no_vault = json(&[
        "add",
        "--starter",
        "--config",
        missing_cfg.to_str().unwrap(),
    ]);
    assert_eq!(no_vault["status"], "starter_preview");
    assert!(no_vault["available_disk_bytes"].is_null());
    assert_eq!(no_vault["entries"][0]["disk_fit"], "unknown");
    assert!(!binary(&["add", "--starter", "--review"]).status.success());

    // End-to-end catalog-backup -> catalog-restore via CLI.
    let snap = root.join("cli-snap.sqlite3");
    let backup = json(&[
        "catalog-backup",
        "--config",
        cfg,
        "--output",
        snap.to_str().unwrap(),
    ]);
    for name in [
        "catalog.sqlite3",
        "catalog.sqlite3-wal",
        "catalog.sqlite3-shm",
    ] {
        let _ = fs::remove_file(root.join("catalog").join(name));
    }
    let restored = json(&[
        "catalog-restore",
        "--config",
        cfg,
        "--snapshot",
        snap.to_str().unwrap(),
        "--sha256",
        backup["sha256"].as_str().unwrap(),
    ]);
    assert_eq!(restored["vault_id"], backup["vault_id"]);
    assert_eq!(restored["custody_count"], 2);

    // End-to-end read-only MCP stdio session via the compiled binary.
    let expected_budget = json(&["replica-budget", "--config", cfg, "--available-bytes", "0"]);
    assert_eq!(expected_budget["originals_without_backup"], 2);
    assert_eq!(expected_budget["fits_payload"], false);
    let mut child = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .args(["mcp", "--config", cfg])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn modelprepper mcp");
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"vault_brief"}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            serde_json::json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{"name":"vault_replica_budget","arguments":{"available_bytes":0}}
            })
        )
        .unwrap();
    }
    let output = child.wait_with_output().expect("wait mcp");
    assert!(
        output.status.success(),
        "mcp exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let mcp_lines: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(mcp_lines.len(), 3);
    assert_eq!(mcp_lines[0]["result"]["serverInfo"]["name"], "modelprepper");
    assert_eq!(mcp_lines[1]["result"]["isError"], false);
    assert_eq!(
        mcp_lines[1]["result"]["structuredContent"]["recorded_originals"],
        2
    );
    assert_eq!(
        mcp_lines[1]["result"]["structuredContent"]["network_contact"],
        false
    );
    assert_eq!(mcp_lines[2]["result"]["isError"], false);
    assert_eq!(mcp_lines[2]["result"]["structuredContent"], expected_budget);

    // Offline recovery locator qualification via CLI (mirror-only without --plan).
    let locator_file = root.join("openface-locator.json");
    fs::write(
        &locator_file,
        serde_json::json!({
            "schema_version": 1,
            "source_id": "openface",
            "source_release": "v0.3.4",
            "locator_uri": "magnet:?xt=urn:btih:7777777777777777777777777777777777777777",
            "infohash": "7777777777777777777777777777777777777777",
            "repo_id": "example/tiny-model",
            "revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "representation": "original",
            "files": [
                {
                    "path": "model.safetensors",
                    "size_bytes": 1024,
                    "digest_kind": "torrent_piece_root",
                    "digest_value": "6666666666666666666666666666666666666666666666666666666666666666"
                }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let locator_out = binary(&[
        "verify-locator",
        "--manifest",
        locator_file.to_str().unwrap(),
        "--json",
    ]);
    assert!(!locator_out.status.success());
    let locator_json: serde_json::Value = serde_json::from_slice(&locator_out.stdout).unwrap();
    assert_eq!(locator_json["coverage"], "unverified_no_review");
    assert_eq!(locator_json["publisher_provenance_established"], false);
    assert_eq!(locator_json["network_contact"], false);

    // Dry-run retention preview via CLI (never mutates vault or removes files).
    let retention = json(&[
        "retention-preview",
        "--config",
        cfg,
        "--mode",
        "make-room",
        "--keep-revisions",
        "1",
    ]);
    assert_eq!(retention["dry_run"], true);
    assert_eq!(retention["vault_mutated"], false);
    assert_eq!(retention["removal_authorized"], false);
    assert_eq!(retention["network_contact"], false);

    // Offline manual news-check via CLI.
    let news_feed = root.join("news.json");
    fs::write(
        &news_feed,
        serde_json::json!({
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Publisher Updates",
            "_modelprepper_source_kind": "publisher_announcement",
            "items": [{
                "title": "example/model remains public",
                "url": "https://huggingface.co/example/model",
                "date_published": "2026-12-15"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let news = json(&["news-check", "--feed", news_feed.to_str().unwrap()]);
    assert_eq!(news["network_contact"], false);
    assert_eq!(news["is_access_alert"], false);
    assert_eq!(news["publisher_removal_established"], false);
    assert_eq!(news["transfer_authorized"], false);
    assert_eq!(news["publisher_announcement_count"], 1);

    // Offline languages catalog via CLI.
    let langs = json(&["languages", "--lang", "haw"]);
    assert_eq!(langs["active"]["tag"], "haw");
    assert_eq!(langs["network_contact"], false);
    assert_eq!(langs["locales"].as_array().unwrap().len(), 50);

    // Offline hub discovery snapshot replay via CLI (--from-snapshot).
    let snap_file = root.join("hub-discovery.json");
    fs::write(
        &snap_file,
        serde_json::json!({
            "schema_version": 1,
            "retrieved_at_utc": "2026-12-15T12:00:00Z",
            "publisher_host": "huggingface.co",
            "network_route": "direct",
            "query": {
                "search": "qwen",
                "limit": 10,
                "max_pages": 1
            },
            "pages_fetched": 1,
            "partial": false,
            "truncated_at_page_limit": false,
            "candidates": [{
                "position": 0,
                "repo_id": "Qwen/Qwen2.5-0.5B-Instruct",
                "pipeline_tag": "text-generation",
                "downloads": 100,
                "likes": 10,
                "gated": false,
                "private": false
            }],
            "ranked": false,
            "absence_implies_removal": false,
            "license_verified": false,
            "transfer_authorized": false,
            "network_contact": true,
            "guidance": "Snapshot only."
        })
        .to_string(),
    )
    .unwrap();
    let hub_snap = json(&[
        "discover-hub",
        "--from-snapshot",
        snap_file.to_str().unwrap(),
    ]);
    assert_eq!(hub_snap["network_contact"], false);
    assert_eq!(hub_snap["ranked"], false);
    assert_eq!(hub_snap["transfer_authorized"], false);
    assert_eq!(
        hub_snap["candidates"][0]["repo_id"],
        "Qwen/Qwen2.5-0.5B-Instruct"
    );

    // Offline read-only terminal view (`tui --once` in both JSON and text modes).
    let tui_json = json(&["tui", "--config", cfg, "--once", "--tab", "models"]);
    assert_eq!(tui_json["tab"], "models");
    assert!(
        tui_json["screen"]
            .as_str()
            .unwrap()
            .contains("ModelPrepper Terminal View (read-only, offline)")
    );
    let tui_text = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .env("MODELPREPPER_TEXT", "1")
        .args(["tui", "--config", cfg, "--once"])
        .output()
        .unwrap();
    assert!(tui_text.status.success());
    let tui_stdout = String::from_utf8(tui_text.stdout).unwrap();
    assert!(tui_stdout.contains("[*1:Overview*]"));

    let bad_tab = binary(&["tui", "--config", cfg, "--once", "--tab", "unknown"]);
    assert!(!bad_tab.status.success());
    let bad_tab_err: serde_json::Value = serde_json::from_slice(&bad_tab.stderr).unwrap();
    assert_eq!(bad_tab_err["error"]["code"], "invalid_tui_tab");

    let json_no_once = binary(&["tui", "--json", "--config", cfg]);
    assert!(!json_no_once.status.success());
    let json_no_once_err: serde_json::Value = serde_json::from_slice(&json_no_once.stderr).unwrap();
    assert_eq!(json_no_once_err["error"]["code"], "tui_json_requires_once");
}

#[test]
fn explain_requires_explicit_send_and_keeps_the_local_report_on_failure() {
    use serde_json::Value;
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("private-config.toml");
    fs::write(
        &config,
        toml::to_string(&modelprepper::Config::default_for(
            "catalog".into(),
            "private-models".into(),
        ))
        .unwrap(),
    )
    .unwrap();
    let path = config.to_str().unwrap();
    assert!(binary(&["init", "--config", path]).status.success());
    let db = dir.path().join("catalog/catalog.sqlite3");
    let before = fs::read(&db).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let args = [
        "explain",
        "--config",
        path,
        "--ollama",
        "example:small",
        "--port",
        &port,
        "--json",
    ];
    let preview = binary(&args);
    assert!(preview.status.success(), "{preview:?}");
    let body: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(body["requests_attempted"], 0);
    assert_eq!(body["transfer_authorized"], false);
    assert_eq!(body["brief"]["recorded_originals"], 0);
    assert!(!body.to_string().contains("private-"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(listener);
    let mut send = args.to_vec();
    send.push("--send-local");
    let failed = binary(&send);
    assert!(!failed.status.success());
    let report: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert_eq!(report["requests_attempted"], 1);
    assert!(report["failure"].is_string());
    assert_eq!(report["brief"]["catalog_ready"], true);
    assert!(report["summary_untrusted"].is_null());
    assert_eq!(before, fs::read(&db).unwrap());
    assert!(binary(&["brief", "--config", path]).status.success());
    assert!(
        !binary(&["brief", "--config", path, "--send-local"])
            .status
            .success()
    );
}

#[test]
fn lineup_respects_target_allowance_and_a_disconnected_disk() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let volume = root.join("models");
    let mut config = modelprepper::Config::default_for(root.join("catalog"), volume.clone());
    config.storage.min_free_bytes = 1_000_000;
    config.storage.max_stored_bytes = 2_000_000_000;
    modelprepper::vault::initialize(&config).unwrap();
    let path = root.join("vault.toml");
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let run = |extra: &[&str]| {
        let mut args = vec![
            "lineup",
            "--config",
            path.to_str().unwrap(),
            "--memory",
            "24GB",
            "--json",
        ];
        args.extend(extra);
        binary(&args)
    };
    let out = run(&["--budget", "500MB"]);
    assert!(out.status.success(), "{out:?}");
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(plan["planned_bytes"].as_u64().unwrap() <= 500_000_000);
    assert_eq!(plan["remaining_quota_bytes"], 2_000_000_000u64);
    assert_eq!(plan["network_contact"], false);
    assert_eq!(plan["transfer_authorized"], false);
    assert!(
        plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["role"] != "community"
                && (!p["included"].as_bool().unwrap() || p["memory_gb"].as_u64().unwrap() <= 24))
    );
    let expanded = run(&["--archive", "--include-community"]);
    assert!(expanded.status.success());
    let more: serde_json::Value = serde_json::from_slice(&expanded.stdout).unwrap();
    assert!(
        more["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["role"] == "community")
    );
    assert!(more["planned_bytes"].as_u64().unwrap() <= 2_000_000_000);
    assert!(
        modelprepper::vault::proposals(&config, None, 10)
            .unwrap()
            .proposals
            .is_empty()
    );
    fs::rename(&volume, root.join("detached")).unwrap();
    assert!(!run(&[]).status.success());
    assert!(!volume.exists());
}

#[test]
fn required_system_mount_blocks_before_watch_and_config_access() {
    let dir = TempDir::new().unwrap();
    let out = binary(&[
        "watch",
        "--config",
        dir.path().join("absent").to_str().unwrap(),
        "--require-data-uuid",
        "not-a-uuid",
        "--journal-events",
        "--json",
    ]);
    assert!(!out.status.success());
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(message.contains("invalid_data_uuid"));
    assert!(!message.contains("modelprepper-watch-v1"));
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn retention_preview_uses_persisted_config_defaults_and_allows_overrides() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let models = root.join("models");
    let cfg = root.join("config.toml");
    let setup = binary(&[
        "setup",
        "--root",
        models.to_str().unwrap(),
        "--budget",
        "10 GB",
        "--reserve",
        "1 GB",
        "--config",
        cfg.to_str().unwrap(),
        "--yes",
    ]);
    assert!(setup.status.success(), "{setup:?}");

    let preset = binary(&[
        "settings",
        "--config",
        cfg.to_str().unwrap(),
        "preset",
        "prepared",
        "--json",
    ]);
    assert!(preset.status.success(), "{preset:?}");

    let cap = binary(&[
        "settings",
        "--config",
        cfg.to_str().unwrap(),
        "set",
        "stash-cap",
        "4GB",
        "--json",
    ]);
    assert!(cap.status.success(), "{cap:?}");

    let preview = binary(&[
        "retention-preview",
        "--config",
        cfg.to_str().unwrap(),
        "--json",
    ]);
    assert!(preview.status.success(), "{preview:?}");
    let json: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(json["policy"]["mode"], "make-room");
    assert_eq!(json["policy"]["keep_revisions"], 2);
    assert_eq!(json["policy"]["stash_cap_bytes"], 4_000_000_000u64);
    assert_eq!(json["dry_run"], true);
    assert_eq!(json["removal_authorized"], false);

    let overridden = binary(&[
        "retention-preview",
        "--config",
        cfg.to_str().unwrap(),
        "--mode",
        "keep-all",
        "--keep-revisions",
        "5",
        "--stash-cap",
        "2GB",
        "--json",
    ]);
    assert!(overridden.status.success(), "{overridden:?}");
    let ov: serde_json::Value = serde_json::from_slice(&overridden.stdout).unwrap();
    assert_eq!(ov["policy"]["mode"], "keep-all");
    assert_eq!(ov["policy"]["keep_revisions"], 5);
    assert_eq!(ov["policy"]["stash_cap_bytes"], 2_000_000_000u64);
}

#[test]
fn pq_hybrid_signing_renewal_and_policy_cli() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let models = root.join("models");
    let cfg = root.join("config.toml");
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("model.safetensors"), b"tiny-weights").unwrap();

    assert!(
        binary(&[
            "setup",
            "--root",
            models.to_str().unwrap(),
            "--budget",
            "10 GB",
            "--reserve",
            "1 GB",
            "--config",
            cfg.to_str().unwrap(),
            "--yes",
        ])
        .status
        .success()
    );
    let mut parsed = modelprepper::Config::parse(&fs::read_to_string(&cfg).unwrap()).unwrap();
    parsed.storage.min_free_bytes = 1024;
    let imported = modelprepper::vault::import_baseline(
        &parsed,
        &src,
        "example/pq-cli",
        "0123456789abcdef0123456789abcdef01234567",
        "primary",
    )
    .unwrap();

    let ed_key = root.join("ed.key");
    let hyb_key = root.join("hyb.key");
    assert!(
        binary(&[
            "sign",
            "keygen",
            "--algorithm",
            "ed25519",
            "--output",
            ed_key.to_str().unwrap(),
            "--json",
        ])
        .status
        .success()
    );
    let hyb_out = binary(&[
        "sign",
        "keygen",
        "--algorithm",
        "hybrid-ed25519-ml-dsa-65",
        "--output",
        hyb_key.to_str().unwrap(),
        "--json",
    ]);
    assert!(hyb_out.status.success(), "{hyb_out:?}");
    let hyb_json: serde_json::Value = serde_json::from_slice(&hyb_out.stdout).unwrap();
    assert_eq!(hyb_json["algorithm"], "hybrid-ed25519-ml-dsa-65");

    assert!(
        binary(&[
            "sign",
            "bundle",
            "--config",
            cfg.to_str().unwrap(),
            "--plan",
            &imported.plan_id,
            "--key",
            ed_key.to_str().unwrap(),
            "--json",
        ])
        .status
        .success()
    );
    assert!(
        !binary(&[
            "sign",
            "verify",
            "--bundle",
            imported.path.to_str().unwrap(),
            "--policy",
            "pq-required",
            "--json",
        ])
        .status
        .success()
    );

    let renew_out = binary(&[
        "sign",
        "bundle",
        "--config",
        cfg.to_str().unwrap(),
        "--plan",
        &imported.plan_id,
        "--key",
        hyb_key.to_str().unwrap(),
        "--renew",
        "--json",
    ]);
    assert!(renew_out.status.success(), "{renew_out:?}");
    let renew_json: serde_json::Value = serde_json::from_slice(&renew_out.stdout).unwrap();
    assert_eq!(renew_json["renewed_from_count"], 1);

    let anchor_path = root.join("anchor.json");
    fs::write(
        &anchor_path,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "policy": "hybrid-required",
            "keys": [{
                "key_id": hyb_json["key_id"],
                "algorithm": "hybrid-ed25519-ml-dsa-65",
                "public_key_hex": hyb_json["public_key_hex"],
                "secondary_public_key_hex": hyb_json["secondary_public_key_hex"],
                "status": "active"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let verify_out = binary(&[
        "sign",
        "verify",
        "--bundle",
        imported.path.to_str().unwrap(),
        "--policy",
        "pq-required",
        "--trust-anchor",
        anchor_path.to_str().unwrap(),
        "--json",
    ]);
    assert!(verify_out.status.success(), "{verify_out:?}");
    let vj: serde_json::Value = serde_json::from_slice(&verify_out.stdout).unwrap();
    assert_eq!(vj["post_quantum_verified"], true);
    assert_eq!(vj["classical_only"], false);
    assert_eq!(vj["policy"], "hybrid-required");
    assert_eq!(vj["historical_verified_count"], 1);
    assert_eq!(vj["trust_anchor_matched"], true);
}
