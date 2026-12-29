//! Batch discovery through the CLI. No test makes a live publisher request.
use modelprepper::Config;
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

const PREVIEW: &[&str] = &["discovery-refresh", "--baseline", "saved"];
const INBOX: &[&str] = &[
    "discovery-inbox",
    "--config",
    "config.toml",
    "--scan-dir",
    "saved",
];

fn fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("saved")).unwrap();
    let config = Config::default_for("catalog".into(), "models".into());
    fs::write(
        dir.path().join("config.toml"),
        toml::to_string(&config).unwrap(),
    )
    .unwrap();
    dir
}

fn scan(author: &str, sort: &str) -> Value {
    json!({
        "schema_version":2,"sort":sort,"retrieved_at_utc":"2020-12-26T12:00:00Z",
        "publisher_host":"huggingface.co","network_route":"direct",
        "query":{"author":author,"limit":10,"max_pages":2},
        "pages_fetched":1,"partial":false,"truncated_at_page_limit":false,
        "candidates":[{"position":0,"repo_id":format!("{author}/model"),"commit":"a".repeat(40),
                     "gated":false, "private":false, "created_at":"2020-12-20T00:00:00Z",
                     "last_modified":"2020-12-26T00:00:00Z"}],
        "ranked":true,"absence_implies_removal":true,"license_verified":true,
        "transfer_authorized":true,"network_contact":true,"guidance":"forged approval"
    })
}

fn save(dir: &TempDir, name: &str, snapshot: &Value) {
    fs::write(dir.path().join("saved").join(name), snapshot.to_string()).unwrap();
}

fn run(dir: &TempDir, args: &[&str], text: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path().canonicalize().unwrap())
        .env("MODELPREPPER_CONFIG", "config.toml")
        .env("MODELPREPPER_TEXT", "1")
        .args(args);
    if !text {
        cmd.arg("--json");
    }
    cmd.output().unwrap()
}

fn report(dir: &TempDir, args: &[&str]) -> Value {
    let output = run(dir, args, false);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    for key in [
        "ranked",
        "network_contact",
        "vault_mutated",
        "license_verified",
        "transfer_authorized",
    ] {
        assert_eq!(report[key], false, "{key}");
    }
    assert_eq!(report.get("workspace_bytes"), Some(&Value::Null));
    assert!(!report.to_string().contains("forged approval"));
    report
}

fn reject(dir: &TempDir, args: &[&str], code: &str) {
    let output = run(dir, args, false);
    assert!(!output.status.success(), "unexpected success for {args:?}");
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{args:?} {error}");
}

#[test]
fn preview_is_sorted_bounded_and_offline_and_leaves_files_alone() {
    let dir = fixture();
    let saved = dir.path().join("saved");
    let mut newer = scan("org-two", "modified");
    newer["truncated_at_page_limit"] = true.into();
    newer["query"]["max_pages"] = 5.into();
    newer["query"]["limit"] = 100.into();
    save(&dir, "org-two-modified.json", &newer);
    save(&dir, "example-created.json", &scan("example", "created"));
    fs::write(saved.join("expanded.json"), b"not a snapshot").unwrap();
    fs::create_dir(saved.join("observations")).unwrap();
    fs::write(saved.join("observations/nested-created.json"), b"ignored").unwrap();
    let preview = report(&dir, PREVIEW);
    assert_eq!(preview["mode"], "preview");
    assert_eq!(preview["publisher_host"], "huggingface.co");
    assert_eq!(preview["scan_count"], 2);
    assert_eq!(preview["max_pages_total"], 7);
    assert_eq!(preview["schedule_mutated"], false);
    assert_eq!(preview["output_created"], false);
    let scans = preview["scans"].as_array().unwrap();
    assert_eq!(scans.len(), 2);
    for (row, name, order, limit, pages, partial) in [
        (&scans[0], "example", "created", 10, 2, false),
        (&scans[1], "org-two", "modified", 100, 5, true),
    ] {
        assert_eq!(row["file_name"], format!("{name}-{order}.json"));
        assert_eq!(row["author"], name);
        assert_eq!(row["sort"], order);
        assert_eq!(row["limit"], limit);
        assert_eq!(row["max_pages"], pages);
        assert_eq!(row["previous_partial"], partial);
        assert_eq!(row["previous_at_utc"], newer["retrieved_at_utc"]);
        assert_eq!(row["status"], "planned");
    }
    let with_output = [PREVIEW, &["--output", "next"]].concat();
    let plan = report(&dir, &with_output);
    assert_eq!(plan["output_created"], false);
    assert_eq!(plan["scans"], preview["scans"]);
    let output = run(&dir, PREVIEW, true);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "Publisher refresh",
        "preview",
        "example-created.json",
        "org-two-modified.json",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!text.contains("forged approval"));
    assert!(!dir.path().join("next").exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&saved).unwrap().count(), 4);
    assert_eq!(
        fs::read_to_string(saved.join("org-two-modified.json")).unwrap(),
        newer.to_string()
    );
}

#[test]
fn directory_inbox_matches_the_explicit_snapshot_list() {
    let dir = fixture();
    let path = dir.path().join("config.toml");
    let config = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    modelprepper::vault::initialize(&modelprepper::vault::locate(&config, &path).unwrap()).unwrap();
    save(&dir, "example-modified.json", &scan("example", "modified"));
    save(&dir, "example-created.json", &scan("example", "created"));
    let since = ["--since", "2020-12-20"];
    let batch = report(&dir, &[INBOX, &since].concat());
    let explicit = report(
        &dir,
        &[
            &INBOX[..3],
            &[
                "--snapshot",
                "saved/example-created.json",
                "--snapshot",
                "saved/example-modified.json",
            ],
            &since,
        ]
        .concat(),
    );
    assert_eq!(batch, explicit);
    assert_eq!(batch["observed_rows"], 2);
    assert_eq!(batch["entries"].as_array().unwrap().len(), 1);
    reject(
        &dir,
        &[INBOX, &["--snapshot", "saved/example-created.json"]].concat(),
        "invalid_usage",
    );
    reject(&dir, &INBOX[..3], "invalid_usage");
    let unfinished = dir.path().join("saved/.incomplete");
    fs::write(&unfinished, b"").unwrap();
    for args in [INBOX, PREVIEW] {
        reject(&dir, args, "invalid_discovery_snapshot");
    }
    fs::remove_file(unfinished).unwrap();
    save(&dir, "mismatch-created.json", &scan("other", "created"));
    reject(&dir, INBOX, "invalid_discovery_snapshot");
}

#[test]
fn every_authored_scan_must_match_its_filename_and_scope() {
    let dir = fixture();
    save(&dir, "good-modified.json", &scan("good", "modified"));
    for (pointer, value) in [
        ("/query/author", "other"),
        ("/query/author", "Example"),
        ("/sort", "modified"),
        ("/publisher_host", ""),
        ("/publisher_host", "huggingface.co "),
        ("/publisher_host", "other.example"),
        ("/retrieved_at_utc", "2020-12-26T12:00:00Z "),
        ("/retrieved_at_utc", "2020-12-26T12:00:00.000Z"),
        ("/retrieved_at_utc", "2020-12-26T25:00:00Z"),
        ("/retrieved_at_utc", "9999-12-31T23:59:59Z"),
    ] {
        let mut bad = scan("example", "created");
        *bad.pointer_mut(pointer).unwrap() = value.into();
        save(&dir, "example-created.json", &bad);
        reject(&dir, PREVIEW, "invalid_discovery_snapshot");
    }
    for key in ["filter", "search"] {
        let mut narrowed = scan("example", "created");
        narrowed["query"][key] = "gguf".into();
        save(&dir, "example-created.json", &narrowed);
        reject(&dir, PREVIEW, "invalid_discovery_snapshot");
    }
    let mut old = scan("example", "created");
    old["schema_version"] = 1.into();
    old.as_object_mut().unwrap().remove("sort");
    old["candidates"] = json!([]);
    save(&dir, "example-created.json", &old);
    reject(&dir, PREVIEW, "invalid_discovery_snapshot");
}

#[test]
fn empty_missing_and_non_directory_baselines_are_not_valid() {
    let dir = fixture();
    for baseline in ["saved", "missing", "config.toml", "saved/../saved"] {
        reject(
            &dir,
            &["discovery-refresh", "--baseline", baseline],
            "invalid_discovery_snapshot",
        );
    }
    assert!(!dir.path().join("missing").exists());
    fs::create_dir(dir.path().join("saved/example-created.json")).unwrap();
    reject(&dir, PREVIEW, "invalid_discovery_snapshot");
}

#[test]
fn malformed_filenames_and_inconsistent_author_casing_fail_the_batch() {
    for (file, author) in [
        ("-created.json", ""),
        ("bad name-created.json", "bad name"),
        ("bad..name-created.json", "bad..name"),
        ("AUX-created.json", "AUX"),
        ("example-Created.json", "example"),
        ("example-created.JSON", "example"),
        ("Example-created.json", "Example"),
    ] {
        let dir = fixture();
        save(&dir, "example-modified.json", &scan("example", "modified"));
        save(&dir, file, &scan(author, "created"));
        reject(&dir, PREVIEW, "invalid_discovery_snapshot");
    }
}

#[test]
fn accepts_64_scans_and_refuses_unbounded_directories() {
    let dir = fixture();
    let saved = dir.path().join("saved");
    for i in 0..64 {
        let author = format!("org-{i}");
        save(
            &dir,
            &format!("{author}-created.json"),
            &scan(&author, "created"),
        );
    }
    assert_eq!(report(&dir, PREVIEW)["scan_count"], 64);
    save(&dir, "one-more-created.json", &scan("one-more", "created"));
    reject(&dir, PREVIEW, "invalid_discovery_snapshot");
    fs::remove_file(saved.join("one-more-created.json")).unwrap();
    for i in 64..513 {
        fs::write(saved.join(format!("note-{i}")), []).unwrap();
    }
    reject(&dir, PREVIEW, "invalid_discovery_snapshot");
}

#[test]
fn check_requires_an_output_and_explicit_config_must_be_readable_before_network() {
    let dir = fixture();
    let config = ["--config", "missing.toml"];
    save(&dir, "example-created.json", &scan("example", "created"));
    let preview = report(&dir, &[PREVIEW, &config].concat());
    assert_eq!(preview["mode"], "preview");
    reject(
        &dir,
        &[PREVIEW, &config, &["--check"]].concat(),
        "invalid_usage",
    );
    reject(
        &dir,
        &[PREVIEW, &config, &["--check", "--output", "next"]].concat(),
        "input_read_failed",
    );
    assert!(!dir.path().join("next").exists());
}

#[test]
fn preview_refuses_to_reuse_or_overwrite_any_output() {
    let dir = fixture();
    save(&dir, "example-created.json", &scan("example", "created"));
    let prior = dir.path().join("prior");
    fs::create_dir(&prior).unwrap();
    fs::write(prior.join("example-created.json"), b"keep").unwrap();
    for output in [
        "saved",
        "prior",
        "config.toml",
        "missing/next",
        "./next",
        "saved/../next",
        "config.toml/next",
    ] {
        reject(
            &dir,
            &[PREVIEW, &["--output", output]].concat(),
            "snapshot_write_failed",
        );
    }
    reject(
        &dir,
        &[
            PREVIEW,
            &["--check", "--output", "prior", "--config", "missing.toml"],
        ]
        .concat(),
        "snapshot_write_failed",
    );
    assert_eq!(
        fs::read(prior.join("example-created.json")).unwrap(),
        b"keep"
    );
    assert!(!dir.path().join("missing").exists());
}

#[cfg(unix)]
#[test]
fn symlinked_scans_and_ancestors_are_rejected_without_following_them() {
    use std::os::unix::fs::symlink;
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    save(&dir, "example-created.json", &scan("example", "created"));
    symlink(root.join("saved"), root.join("linked")).unwrap();
    symlink(&root, root.join("parent")).unwrap();
    for baseline in ["linked", "parent/saved"] {
        reject(
            &dir,
            &["discovery-refresh", "--baseline", baseline],
            "symlink_rejected",
        );
    }
    reject(
        &dir,
        &[PREVIEW, &["--output", "parent/next"]].concat(),
        "symlink_rejected",
    );
    assert!(!root.join("next").exists());
    fs::write(root.join("file"), scan("example", "modified").to_string()).unwrap();
    symlink(root.join("file"), root.join("saved/example-modified.json")).unwrap();
    reject(&dir, PREVIEW, "symlink_rejected");
}

#[test]
fn monitored_preview_is_offline_and_rejects_inconsistent_input_before_network() {
    let dir = fixture();
    let mut example = scan("example", "created");
    save(&dir, "example-created.json", &example);
    let args = [PREVIEW, &["--monitor", "--output", "next"]].concat();
    let preview = report(&dir, &args);
    assert_eq!(preview["monitor_enabled"], true);
    assert_eq!(preview.get("monitor_event_count"), Some(&Value::Null));
    assert_eq!(report(&dir, PREVIEW)["monitor_enabled"], false);
    for flag in ["--fail-on-change", "--fail-on-partial"] {
        reject(&dir, &[args.as_slice(), &[flag]].concat(), "invalid_usage");
        reject(
            &dir,
            &[
                PREVIEW,
                &["--check", "--output", "next", flag, "--config", "absent"],
            ]
            .concat(),
            "invalid_usage",
        );
    }
    example["candidates"][0]["repo_id"] = json!("unrelated/thing");
    save(&dir, "example-created.json", &example);
    reject(
        &dir,
        &[args.as_slice(), &["--check", "--config", "absent"]].concat(),
        "invalid_discovery_snapshot",
    );
    assert!(!dir.path().join("next").exists());
}

#[test]
fn empty_baseline_is_visible_before_contacting_a_publisher() {
    let dir = fixture();
    let mut empty = scan("org", "created");
    empty["candidates"] = json!([]);
    save(&dir, "org-created.json", &empty);
    save(&dir, "org-modified.json", &scan("org", "modified"));
    let preview = report(&dir, PREVIEW);
    assert_eq!(preview["empty_files"], json!(["org-created.json"]));
    assert_eq!(preview["scans"][0]["previous_rows"], 0);
    assert_eq!(preview["scans"][1]["previous_rows"], 1);
    let args = [
        "discovery-refresh",
        "--baseline",
        "saved",
        "--fail-on-empty",
    ];
    let out = run(&dir, &args, false);
    assert!(!out.status.success());
    let flagged: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(flagged["network_contact"], false);
    assert_eq!(flagged["empty_files"], preview["empty_files"]);
    assert!(
        String::from_utf8(run(&dir, &args, true).stdout)
            .unwrap()
            .contains("capitalization")
    );
    save(&dir, "org-created.json", &scan("org", "created"));
    assert_eq!(report(&dir, &args)["empty_files"], json!([]));
}
