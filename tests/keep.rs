use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

fn cli(dir: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path())
        .env("MODELPREPPER_CONFIG", dir.path().join("vault.toml"))
        .args(args)
        .arg("--json")
        .output()
        .unwrap()
}

fn fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    let mut cfg = modelprepper::Config::default_for("catalog".into(), "models".into());
    cfg.storage.min_free_bytes = 1_000_000;
    fs::write(
        dir.path().join("vault.toml"),
        toml::to_string(&cfg).unwrap(),
    )
    .unwrap();
    dir
}

#[test]
fn keep_page_and_preferences_previews_do_not_create_a_vault() {
    let dir = fixture();
    let out = cli(
        &dir,
        &[
            "keep",
            "https://huggingface.co/org/name",
            "--select",
            "small.gguf",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["preferences"]["models"][0]["repo"], "org/name");
    assert_eq!(report["preferences"]["models"][0]["select"], "small.gguf");
    assert_eq!(report["network_contact"], false);
    assert_eq!(report["apply"], false);
    assert_eq!(report["attempted_models"], 0);
    fs::write(
        dir.path().join("preferences.toml"),
        include_str!("../examples/keep.toml"),
    )
    .unwrap();
    let out = cli(&dir, &["keep", "--preferences", "preferences.toml"]);
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["network_contact"], false);
    assert_eq!(report["results"], json!([]));
    assert!(!dir.path().join("catalog").exists());
}

#[test]
fn keep_refuses_mixed_authority_and_malformed_rules() {
    let dir = fixture();
    for args in [
        &["keep", "--preferences", "a", "org/name"][..],
        &["keep", "--preferences", "a", "--select", "x.gguf"],
        &["keep", "https://example.org/org/name"],
        &["keep", "org/name", "--select", "../name.gguf"],
        &["keep"],
    ] {
        assert!(!cli(&dir, args).status.success(), "{args:?}");
    }
    for broken in [
        "max_models = 0",
        "max_models = 129",
        "max_models = 1\nextra = true",
        "max_models = 1\n[[publishers]]\nauthor='org'\nprefix=''\ntasks=['text-generation']\nlimit=1",
    ] {
        fs::write(dir.path().join("a"),format!("schema_version=1\nmax_model_bytes=500\nmax_run_bytes=600\n{broken}\n[[models]]\nrepo='org/name'")).unwrap();
        assert!(!cli(&dir, &["keep", "--preferences", "a"]).status.success());
    }
}

#[test]
fn excluded_model_stays_offline_even_on_apply() {
    let dir = fixture();
    let init = cli(&dir, &["init"]);
    assert!(init.status.success(), "{init:?}");
    fs::write(dir.path().join("a"),"schema_version=1\nmax_model_bytes=500\nmax_run_bytes=600\nmax_models=1\nexclude=['Org/Name']\n[[models]]\nrepo='org/name'").unwrap();
    let result = cli(&dir, &["keep", "--preferences", "a", "--apply"]);
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["network_contact"], false);
    assert_eq!(report["results"][0]["outcome"], "excluded");
    assert_eq!(report["attempted_bytes"], 0);
}

#[test]
fn blocked_route_leaves_the_previous_copy_and_evidence_verifiable() {
    let dir = fixture();
    assert!(cli(&dir, &["init"]).status.success());
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("LICENSE"), "saved evidence").unwrap();
    fs::write(source.join("weights.gguf"), "offline weights").unwrap();
    let saved = cli(
        &dir,
        &[
            "import",
            "--repo",
            "example/model",
            "--revision",
            &"a".repeat(40),
            "--volume",
            "primary",
            "--path",
            source.to_str().unwrap(),
        ],
    );
    assert!(saved.status.success(), "{saved:?}");
    let copy: Value = serde_json::from_slice(&saved.stdout).unwrap();
    let plan = copy["plan_id"].as_str().unwrap();
    fs::remove_dir_all(source).unwrap();
    let blocked = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path())
        .env("MODELPREPPER_CONFIG", dir.path().join("vault.toml"))
        .env("HTTPS_PROXY", "http://private:secret@localhost")
        .args(["keep", "example/model", "--apply", "--json"])
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    let result: Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(result["results"][0]["error"]["code"], "invalid_proxy");
    assert!(!result.to_string().contains("secret"));
    assert_eq!(result["attempted_bytes"], 0);
    let check = cli(&dir, &["verify-sealed", "--plan", plan]);
    assert!(check.status.success(), "{check:?}");
    let verified: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(verified["matched"], true);
}

#[test]
fn transfer_slices_are_opt_in_and_require_repeatable_pins() {
    let dir = fixture();
    let run = |seconds: u64, revision: &str, publishers: &str| {
        fs::write(
            dir.path().join("sliced.toml"),
            format!("schema_version=1\nmax_models=3\nmax_model_bytes=500\nmax_run_bytes=600\ntransfer_slice_seconds={seconds}\n[[models]]\nrepo='org/name'\nrevision='{revision}'\n{publishers}"),
        ).unwrap();
        cli(&dir, &["keep", "--preferences", "sliced.toml"])
    };
    let revision = "a".repeat(40);
    let preview = run(1800, &revision, "");
    assert!(preview.status.success(), "{preview:?}");
    let report: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(report["preferences"]["transfer_slice_seconds"], 1800);
    assert_eq!(report["transfer_slice_reached"], false);
    assert_eq!(report["network_contact"], false);
    let publisher =
        "[[publishers]]\nauthor='org'\nprefix='chat'\ntasks=['text-generation']\nlimit=2";
    for invalid in [
        run(0, &revision, ""),
        run(1800, "main", ""),
        run(1800, &revision, publisher),
    ] {
        assert!(!invalid.status.success());
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid_usage"));
    }
    assert!(!dir.path().join("catalog").exists());
}

const PUBLISHER_RULES: &str = r#"
schema_version = 1
max_models = 3
max_model_bytes = 500
max_run_bytes = 600
transfer_slice_seconds = 60

[[publishers]]
author = "org"
prefix = "chat"
tasks = ["text-generation"]
limit = 2
"#;

#[test]
fn inbox_preview_is_offline_and_requires_a_saved_scan_to_drain() {
    let dir = fixture();
    let queue = dir.path().canonicalize().unwrap().join("queue");
    fs::write(dir.path().join("publisher.toml"), PUBLISHER_RULES).unwrap();
    let preview = |mode| {
        cli(
            &dir,
            &[
                "keep",
                "--preferences",
                "publisher.toml",
                mode,
                queue.to_str().unwrap(),
            ],
        )
    };
    let missing = preview("--scan-to");
    assert!(!missing.status.success());
    assert!(!queue.exists());
    fs::create_dir(&queue).unwrap();
    let scan = preview("--scan-to");
    assert!(scan.status.success(), "{scan:?}");
    let report: Value = serde_json::from_slice(&scan.stdout).unwrap();
    assert_eq!(report["network_contact"], false);
    assert_eq!(report["apply"], false);
    assert_eq!(report["inbox"]["scan_only"], true);
    assert_eq!(report["inbox"]["queued"], 0);
    assert_eq!(report["attempted_models"], 0);
    assert_eq!(report["preferences"]["transfer_slice_seconds"], 60);
    let drain = preview("--from-inbox");
    assert!(!drain.status.success());
    assert!(
        String::from_utf8_lossy(&drain.stderr).contains("No saved publisher scan"),
        "{drain:?}"
    );
    assert_eq!(fs::read_dir(&queue).unwrap().count(), 0);
    assert!(!dir.path().join("catalog").exists());
    assert!(!dir.path().join("models").exists());
}

#[test]
fn inbox_refuses_conflicting_modes_mixed_models_and_vault_paths() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let queue = root.join("queue");
    fs::create_dir(&queue).unwrap();
    let path = queue.to_str().unwrap();
    fs::write(root.join("publisher.toml"), PUBLISHER_RULES).unwrap();
    for args in [
        &["keep", "--scan-to", path][..],
        &["keep", "--from-inbox", path],
        &["keep", "org/name", "--scan-to", path],
        &["keep", "org/name", "--from-inbox", path],
        &[
            "keep",
            "--preferences",
            "publisher.toml",
            "--scan-to",
            path,
            "--from-inbox",
            path,
        ],
    ] {
        let out = cli(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["error"]["code"], "invalid_usage");
    }
    for name in ["catalog", "models"] {
        let managed = root.join(name);
        fs::create_dir(&managed).unwrap();
        let out = cli(
            &dir,
            &[
                "keep",
                "--preferences",
                "publisher.toml",
                "--scan-to",
                managed.to_str().unwrap(),
            ],
        );
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("overlapping_vault_paths"),
            "{out:?}"
        );
        assert_eq!(fs::read_dir(managed).unwrap().count(), 0);
    }
    let mixed = format!(
        "{PUBLISHER_RULES}\n[[models]]\nrepo='org/name'\nrevision='{}'",
        "a".repeat(40)
    );
    fs::write(root.join("mixed.toml"), mixed).unwrap();
    for mode in ["--scan-to", "--from-inbox"] {
        let out = cli(&dir, &["keep", "--preferences", "mixed.toml", mode, path]);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("publisher-only"),
            "{out:?}"
        );
    }
    assert_eq!(fs::read_dir(queue).unwrap().count(), 0);
}
