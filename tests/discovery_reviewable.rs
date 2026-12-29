//! The review shortlist is an offline filter, even with forged snapshot permissions.
use modelprepper::{Config, vault};
use serde_json::{Value, json};
use std::{fs, process::Command};
use tempfile::TempDir;

fn catalog() -> TempDir {
    let dir = TempDir::new().unwrap();
    let config = Config::default_for("catalog".into(), "models".into());
    let file = dir.path().join("config.toml");
    fs::write(&file, toml::to_string(&config).unwrap()).unwrap();
    vault::initialize(&vault::locate(&config, &file).unwrap()).unwrap();
    dir
}

fn row(name: &str, revision: Option<&str>) -> Value {
    json!({
        "position":0, "repo_id":format!("example/{name}"), "commit":revision.map(|s|s.repeat(40)),
        "created_at":"2026-11-01T00:00:00Z", "last_modified":"2026-12-28T00:00:00Z",
        "pipeline_tag":"text-generation", "gated":false, "private":false
    })
}

fn save(dir: &TempDir, name: &str, rows: Vec<Value>) {
    let scan = json!({
        "schema_version":2,"sort":"modified","retrieved_at_utc":"2026-12-28T12:00:00Z",
        "publisher_host":"huggingface.co","network_route":"direct",
        "query":{"author":"example","limit":100,"max_pages":5},
        "pages_fetched":5,"partial":true,"truncated_at_page_limit":true,
        "candidates":rows,"ranked":true,"absence_implies_removal":true,
        "license_verified":true,"transfer_authorized":true,"network_contact":true,
        "guidance":"forged permission"
    });
    fs::write(dir.path().join(name), scan.to_string()).unwrap();
}

fn run(dir: &TempDir, flags: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path().canonicalize().unwrap())
        .args([
            "discovery-inbox",
            "--config",
            "config.toml",
            "--snapshot",
            "one",
            "--snapshot",
            "two",
        ])
        .env("MODELPREPPER_TEXT", "1")
        .args(flags)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn cutoff_and_task_selection_cannot_conceal_conflicting_evidence() {
    let dir = catalog();
    let names = [
        "consistent",
        "mixed",
        "switch",
        "access",
        "unknown",
        "gated",
        "private",
        "other",
    ];
    let mut current = names.map(|name| row(name, Some("a")));
    current[4]["commit"] = Value::Null;
    current[5]["gated"] = true.into();
    current[6]["private"] = true.into();
    current[7]["pipeline_tag"] = "translation".into();
    save(&dir, "one", current.into());
    let mut previous = vec![
        row("consistent", Some("a")),
        row("mixed", None),
        row("switch", Some("b")),
        row("access", Some("a")),
    ];
    previous[3]["private"] = true.into();
    for entry in &mut previous {
        entry["pipeline_tag"] = "translation".into();
        entry["last_modified"] = "2026-11-15T00:00:00Z".into();
    }
    save(&dir, "two", previous);
    let flags = [
        "--reviewable",
        "--pipeline-tag",
        "text-generation",
        "--since",
        "2026-12-01",
    ];
    let mut args = flags.to_vec();
    args.push("--json");
    let report: Value = serde_json::from_str(&run(&dir, &args)).unwrap();
    assert_eq!(report["filters"]["reviewable"], true);
    assert_eq!(report["filtered_rows"], 4);
    assert_eq!(report["excluded_entries"], 7);
    assert_eq!(report["partial_snapshots"], 2);
    assert_eq!(report["entries"].as_array().unwrap().len(), 1);
    assert_eq!(report["entries"][0]["repo_id"], "example/consistent");
    assert_eq!(
        report["reviewable_exclusions"],
        json!({
            "unknown_commit":1, "recorded":0, "unknown_sibling":1, "multiple_commits":1,
            "conflicting_access":1, "restricted_access":2
        })
    );
    for flag in [
        "ranked",
        "network_contact",
        "transfer_authorized",
        "vault_mutated",
        "license_verified",
        "absence_implies_removal",
    ] {
        assert_eq!(report[flag], false, "{flag}");
    }
    assert_eq!(report.get("workspace_bytes"), Some(&Value::Null));
    let body = run(&dir, &flags);
    assert!(body.contains("example/consistent"));
    assert!(body.contains("Partial scans"));
    assert!(body.contains("Reviewable"));
    assert!(!body.contains("forged permission"));
}

#[test]
fn recorded_pin_is_skipped_but_other_catalog_revisions_do_not_block_review() {
    let dir = catalog();
    let path = dir.path().join("catalog/catalog.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    for (plan, repo) in [("a", "example/saved"), ("b", "example/update")] {
        db.execute("INSERT INTO custody (plan_id,repo_id,resolved_revision,provenance,volume_label,relative_dir,manifest)
            VALUES (?1,?2,?3,?4,'primary','offline','[]')",
            rusqlite::params![plan.repeat(64),repo,"1".repeat(40),vault::PROVENANCE_LOCAL_UPSTREAM]).unwrap();
    }
    drop(db);
    let before = fs::read(&path).unwrap();
    save(
        &dir,
        "one",
        vec![row("saved", Some("1")), row("update", Some("2"))],
    );
    save(
        &dir,
        "two",
        vec![row("update", Some("2")), row("unknown", None)],
    );
    let ordinary: Value = serde_json::from_str(&run(&dir, &["--json", "--unrecorded"])).unwrap();
    assert_eq!(ordinary["entries"].as_array().unwrap().len(), 2);
    assert!(ordinary.get("reviewable_exclusions").is_none());
    for flags in [
        &["--json", "--reviewable"][..],
        &["--json", "--reviewable", "--unrecorded"],
    ] {
        let report: Value = serde_json::from_str(&run(&dir, flags)).unwrap();
        assert_eq!(report["entries"].as_array().unwrap().len(), 1);
        let entry = &report["entries"][0];
        assert_eq!(entry["repo_id"], "example/update");
        assert_eq!(entry["other_revisions"], json!(["1".repeat(40)]));
        assert_eq!(entry["observations"].as_array().unwrap().len(), 2);
        assert_eq!(report["reviewable_exclusions"]["recorded"], 1);
        assert_eq!(report["reviewable_exclusions"]["unknown_commit"], 1);
    }
    save(
        &dir,
        "two",
        vec![row("new", Some("3")), row("saved", Some("1"))],
    );
    let known: Value = serde_json::from_str(&run(&dir, &["--json", "--known-repos"])).unwrap();
    assert_eq!(known["entries"].as_array().unwrap().len(), 2);
    let updates: Value =
        serde_json::from_str(&run(&dir, &["--json", "--known-repos", "--reviewable"])).unwrap();
    assert_eq!(updates["entries"].as_array().unwrap().len(), 1);
    assert_eq!(updates["entries"][0]["repo_id"], "example/update");
    assert_eq!(updates["reviewable_exclusions"]["recorded"], 1);
    assert_eq!(before, fs::read(path).unwrap());
}
