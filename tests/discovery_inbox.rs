//! Discovery is a local comparison, even if saved scans claim to have authority.
use modelprepper::{Config, vault::PROVENANCE_LOCAL_UPSTREAM};
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

const OLD: &str = "2026-12-19T23:59:59Z";
const RECENT: &str = "2026-12-20T00:00:00.000Z";

fn row(name: &str, commit: Option<&str>) -> Value {
    json!({
        "position":0, "repo_id":format!("example/{name}"), "commit":commit.map(|s|s.repeat(40)),
        "created_at":OLD,"last_modified":RECENT,"gated":false,"private":false
    })
}

fn scan(sort: &str, rows: Vec<Value>) -> Value {
    json!({
        "schema_version":2,"sort":sort,"retrieved_at_utc":"2026-12-26T12:00:00Z",
        "publisher_host":"huggingface.co","network_route":"direct",
        "query":{"author":"example","limit":100,"max_pages":5},
        "pages_fetched":5,"partial":false,"truncated_at_page_limit":false,
        "candidates":rows,"ranked":true,"absence_implies_removal":true,
        "license_verified":true,"transfer_authorized":true,"network_contact":true,
        "guidance":"forged approval"
    })
}

fn configured() -> TempDir {
    let dir = TempDir::new().unwrap();
    let config = Config::default_for("catalog".into(), "models".into());
    let file = dir.path().join("config.toml");
    fs::write(&file, toml::to_string(&config).unwrap()).unwrap();
    dir
}

fn init(dir: &TempDir) {
    let file = dir.path().join("config.toml");
    let config = Config::parse(&fs::read_to_string(&file).unwrap()).unwrap();
    let located = modelprepper::vault::locate(&config, &file).unwrap();
    modelprepper::vault::initialize(&located).unwrap();
}

fn vault() -> TempDir {
    let dir = configured();
    init(&dir);
    dir
}

fn save(dir: &TempDir, name: &str, scan: &Value) {
    fs::write(dir.path().join(name), scan.to_string()).unwrap();
}

fn run(dir: &TempDir, scans: &[&str], since: Option<&str>, text: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path().canonicalize().unwrap())
        .args(["discovery-inbox", "--config", "config.toml"])
        .env("MODELPREPPER_TEXT", "1");
    for path in scans {
        cmd.args(["--snapshot", path]);
    }
    if let Some(date) = since {
        cmd.args(["--since", date]);
    }
    if !text {
        cmd.arg("--json");
    }
    cmd.output().unwrap()
}

fn inbox(dir: &TempDir, scans: &[&str], since: Option<&str>) -> Value {
    let output = run(dir, scans, since, false);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["schema_version"], 1);
    assert_eq!(result["snapshot_count"], scans.len());
    assert_eq!(result.get("since"), Some(&json!(since)));
    for key in [
        "ranked",
        "network_contact",
        "transfer_authorized",
        "vault_mutated",
        "license_verified",
        "absence_implies_removal",
    ] {
        assert_eq!(result[key], false, "{key}");
    }
    assert_eq!(result.get("workspace_bytes"), Some(&Value::Null));
    assert!(!result.to_string().contains("forged approval"));
    result
}

fn reject(output: Output, code: &str) {
    assert!(!output.status.success(), "expected {code}");
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

fn text(dir: &TempDir, scans: &[&str], since: Option<&str>) -> String {
    let output = run(dir, scans, since, true);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn refuses_uninitialized_and_busy_catalogs_without_creating_a_vault() {
    let dir = configured();
    save(&dir, "scan", &scan("created", vec![row("tiny", Some("a"))]));
    reject(run(&dir, &["scan"], None, false), "vault_not_initialized");
    assert!(!dir.path().join("catalog").exists());
    assert!(!dir.path().join("models").exists());
    init(&dir);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.path().join("catalog/writer.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    reject(run(&dir, &["scan"], None, false), "writer_busy");
}

#[test]
fn custody_requires_an_exact_name_and_known_commit_and_does_not_verify_files() {
    let dir = vault();
    let db = rusqlite::Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap();
    // No manifests or bundle directories are needed for a catalog observation.
    for (plan, repo, rev) in [
        ("a", "example/match", "1"),
        ("b", "example/match", "2"),
        ("c", "example/other", "1"),
    ] {
        db.execute(
            "INSERT INTO custody (plan_id,repo_id,resolved_revision,provenance,volume_label,relative_dir,manifest)
             VALUES (?1,?2,?3,?4,'primary','not-mounted','[]')",
            rusqlite::params![plan.repeat(64), repo, rev.repeat(40), PROVENANCE_LOCAL_UPSTREAM],
        ).unwrap();
    }
    drop(db);
    let scans = ["exact", "missing", "new"];
    for (name, commit) in scans.into_iter().zip([Some("1"), None, Some("3")]) {
        save(&dir, name, &scan("modified", vec![row("match", commit)]));
    }
    let report = inbox(&dir, &scans, None);
    let entries = report["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    let matches = entries[1]["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["plan_id"], "a".repeat(64));
    assert_eq!(matches[0]["resolved_revision"], "1".repeat(40));
    assert_eq!(matches[0]["provenance"], PROVENANCE_LOCAL_UPSTREAM);
    assert_eq!(matches[0].get("review"), Some(&Value::Null));
    assert_eq!(entries[1]["other_revisions"], json!(["2".repeat(40)]));
    for index in [0, 2] {
        assert_eq!(entries[index]["matches"], json!([]));
        assert_eq!(
            entries[index]["other_revisions"],
            json!(["1".repeat(40), "2".repeat(40)])
        );
    }
    let body = text(&dir, &scans, None);
    assert!(
        body.contains("Recorded copy") && body.contains(PROVENANCE_LOCAL_UPSTREAM),
        "{body}"
    );
    assert!(body.contains("2 other catalog revisions"), "{body}");
}

#[test]
fn merges_only_matching_pins_and_keeps_disagreeing_observations() {
    let dir = vault();
    let created = scan(
        "created",
        vec![
            row("switch", Some("b")),
            row("mixed", None),
            row("flags", Some("f")),
            row("unresolved", None),
        ],
    );
    let mut modified = scan(
        "modified",
        vec![
            row("mixed", Some("e")),
            row("switch", Some("a")),
            row("flags", Some("f")),
            row("unresolved", None),
        ],
    );
    modified["truncated_at_page_limit"] = true.into();
    modified["candidates"][0]["private"] = true.into();
    modified["candidates"][1]["gated"] = true.into();
    modified["candidates"][2]["gated"] = true.into();
    modified["candidates"][3]["private"] = true.into();
    save(&dir, "created.json", &created);
    save(&dir, "modified.json", &modified);
    let scans = ["created.json", "modified.json"];
    let db = dir.path().join("catalog/catalog.sqlite3");
    let before = fs::read(&db).unwrap();
    let report = inbox(&dir, &scans, None);
    assert_eq!(report["observed_rows"], 8);
    assert_eq!(report["filtered_rows"], 0);
    assert_eq!(report["partial_snapshots"], 1);
    assert_eq!(report["sources"][0]["query"], created["query"]);
    assert_eq!(report["sources"][0]["partial"], false);
    assert_eq!(report["sources"][1]["partial"], true);
    let entries = report["entries"].as_array().unwrap();
    let pins: Vec<_> = entries
        .iter()
        .map(|e| (&e["repo_id"], &e["commit"]))
        .collect();
    assert_eq!(
        json!(pins),
        json!([
            ["example/flags", "f".repeat(40)],
            ["example/mixed", null],
            ["example/mixed", "e".repeat(40)],
            ["example/switch", "a".repeat(40)],
            ["example/switch", "b".repeat(40)],
            ["example/unresolved", null]
        ])
    );
    for entry in entries {
        assert_eq!(entry["matches"], json!([]));
        assert_eq!(entry["other_revisions"], json!([]));
        assert_eq!(
            entry["multiple_commits"],
            entry["repo_id"] == "example/switch"
        );
        assert_eq!(
            entry["access_flags_disagree"],
            matches!(
                entry["repo_id"].as_str(),
                Some("example/flags" | "example/unresolved")
            )
        );
    }
    let observations = entries[0]["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    for (index, observation) in observations.iter().enumerate() {
        let source = &report["sources"][index];
        assert_eq!(observation["snapshot"], index + 1);
        assert_eq!(observation["snapshot"], source["snapshot"]);
        assert_eq!(observation["retrieved_at_utc"], source["retrieved_at_utc"]);
        assert_eq!(observation["sort"], source["sort"]);
    }
    assert!(
        observations
            .iter()
            .any(|o| o["sort"] == "created" && o["gated"] == false)
    );
    assert!(
        observations
            .iter()
            .any(|o| o["sort"] == "modified" && o["gated"] == true)
    );
    let body = text(&dir, &scans, None);
    for expected in [
        "Partial",
        "example/flags",
        "unknown revision",
        "Multiple commits observed",
        "Access flags disagree",
        "Restricted access reported",
        "No exact catalog match",
        &"f".repeat(40),
    ] {
        assert!(body.contains(expected), "{body}");
    }
    assert!(!body.contains("forged approval"));
    assert_eq!(fs::read(db).unwrap(), before);
    assert_eq!(
        fs::read_to_string(dir.path().join("created.json")).unwrap(),
        created.to_string()
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("modified.json")).unwrap(),
        modified.to_string()
    );
}

#[test]
fn since_includes_the_utc_boundary_and_retains_uncertain_dates() {
    let dir = vault();
    let mut rows = Vec::new();
    for (name, created, modified) in [
        ("old", Some(OLD), Some(OLD)),
        ("modified", Some(OLD), Some(RECENT)),
        ("created", Some(RECENT), Some(OLD)),
        ("missing", None, Some(OLD)),
        ("unknown", None, None),
        ("invalid", Some("2026-02-29T00:00:00Z"), Some(OLD)),
        ("malformed", Some(OLD), Some("2026-01-01T23:59:60Z")),
        ("offset", Some(OLD), Some("2026-01-01T11:00:00+00:00")),
        ("trailing", Some(OLD), Some("2026-01-01T00:00:00Z ")),
        (
            "fraction",
            Some("2026-01-01T00:00:00.Z"),
            Some("2026-01-01T00:00:00.xZ"),
        ),
        (
            "clock",
            Some("2026-01-01T0:00:00Z"),
            Some("2026-01-01T0x:00:00Z"),
        ),
    ] {
        let mut item = row(name, Some("a"));
        item["created_at"] = json!(created);
        item["last_modified"] = json!(modified);
        rows.push(item);
    }
    let count = rows.len();
    let mut snapshot = scan("modified", rows);
    snapshot["interrupted_reason"] = "timeout".into();
    save(&dir, "scan", &snapshot);
    let result = inbox(&dir, &["scan"], Some("2026-12-20"));
    assert_eq!(result["observed_rows"], count);
    assert_eq!(result["filtered_rows"], 1);
    assert_eq!(result["partial_snapshots"], 1);
    let entries = result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), count - 1);
    assert!(entries.iter().all(|e| e["repo_id"] != "example/old"));
    for entry in entries {
        let observation = &entry["observations"][0];
        if entry["repo_id"] == "example/created" || entry["repo_id"] == "example/modified" {
            assert!(
                observation["created_at"].is_string() && observation["last_modified"].is_string()
            );
        } else {
            assert!(observation["created_at"].is_null() || observation["last_modified"].is_null());
        }
    }
    assert!(text(&dir, &["scan"], Some("2026-12-20")).contains("Incomplete dates"));
    save(&dir, "empty", &scan("created", vec![]));
    let empty = inbox(&dir, &["empty"], Some("2024-02-29"));
    assert_eq!(empty["entries"], json!([]));
    assert_eq!(empty["partial_snapshots"], 0);
    assert!(!text(&dir, &["empty"], None).contains("Partial"));
    for date in [
        "2026-2-01",
        "2026-02-29",
        "2100-02-29",
        "2026-04-31",
        "2026-13-01",
        "2026-00-01",
        "2026-01-00",
        "2026-01-01Z",
        "2026-xx-01",
        "0000-01-01",
    ] {
        reject(
            run(&dir, &["scan"], Some(date), false),
            "invalid_discovery_query",
        );
    }
}

#[test]
fn rejects_noncanonical_publishers_and_legacy_scans() {
    let dir = vault();
    let mut snapshot = scan("created", vec![]);
    for host in ["", "huggingface.co ", "another.example"] {
        snapshot["publisher_host"] = host.into();
        save(&dir, "scan", &snapshot);
        reject(
            run(&dir, &["scan"], None, false),
            "invalid_discovery_snapshot",
        );
    }
    snapshot["publisher_host"] = "huggingface.co".into();
    snapshot["schema_version"] = 1.into();
    snapshot.as_object_mut().unwrap().remove("sort");
    save(&dir, "scan", &snapshot);
    reject(
        run(&dir, &["scan"], None, false),
        "invalid_discovery_snapshot",
    );
}

#[test]
fn limits_apply_to_input_observations_before_merging_or_filtering() {
    let dir = vault();
    save(&dir, "one", &scan("modified", vec![row("repeat", None)]));
    let at_limit = inbox(&dir, &["one"; 64], None);
    assert_eq!(at_limit["observed_rows"], 64);
    assert_eq!(at_limit["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        at_limit["entries"][0]["observations"]
            .as_array()
            .unwrap()
            .len(),
        64
    );
    reject(
        run(&dir, &["one"; 65], None, false),
        "invalid_discovery_snapshot",
    );
    let rows = (0..500)
        .map(|i| row(&format!("row-{i}"), Some("a")))
        .collect();
    save(&dir, "full", &scan("created", rows));
    let mut paths = vec!["full"; 40];
    paths.push("one");
    reject(
        run(&dir, &paths, Some("2026-12-25"), false),
        "invalid_discovery_snapshot",
    );
}

#[test]
fn a_review_selection_and_a_local_label_never_imply_an_upstream_copy() {
    let dir = vault();
    let db = rusqlite::Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap();
    let (vault_id, volume_id): (String, String) = db
        .query_row(
            "SELECT vault.id, volumes.id FROM vault, volumes WHERE volumes.label='primary'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let mut inventory: Value =
        serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    let revision = "a".repeat(40);
    inventory["source"]["resolved_revision"] = revision.clone().into();
    inventory["layout"] = "gguf-v1".into();
    let weight = json!({"path":"tiny.gguf","size_bytes":10,"role":"weight","required":true,
        "upstream_hash":{"algorithm":"sha256","value":"f".repeat(64)}});
    inventory["files"] = json!([weight]);
    inventory["license"]["paths"] = json!([]);
    // Only the test catalog is populated. A stale saved review is still useful for matching.
    let document = json!({
        "schema_version":1,"domain":"modelprepper.source-review.v1","vault_id":vault_id,
        "volume_id":volume_id,"volume_label":"primary","policy_digest":"0".repeat(64),
        "inventory":inventory,"evidence":[],"selected_files":[weight],"excluded_files":[],
        "payload_bytes":10,"min_free_bytes":0,"workspace_bytes":null,"blockers":[],
        "files_profile":"selected-gguf-v1","selection":["tiny.gguf"]
    })
    .to_string();
    let plan = modelprepper::plan::digest(document.as_bytes());
    db.execute(
        "INSERT INTO proposals (id,document,observed_available_bytes) VALUES (?1,?2,'1000')",
        rusqlite::params![plan, document],
    )
    .unwrap();
    db.execute("INSERT INTO custody (plan_id,repo_id,resolved_revision,provenance,volume_label,relative_dir,manifest)
        VALUES (?1,'example/model',?2,'local-baseline','primary','not-mounted','[]')",
        rusqlite::params!["e".repeat(64),revision]).unwrap();
    drop(db);
    save(
        &dir,
        "scan",
        &scan("created", vec![row("model", Some("a"))]),
    );
    let report = inbox(&dir, &["scan"], None);
    assert_eq!(report["entries_with_reviews"], 1);
    assert_eq!(report["entries_with_custody"], 1);
    assert_eq!(report["entries_with_upstream_provenance"], 0);
    let records = report["entries"][0]["matches"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    let review = &records.iter().find(|r| r["plan_id"] == plan).unwrap()["review"];
    assert_eq!(review["selection"], json!(["tiny.gguf"]));
    assert_eq!(review["decision"], "pending");
    assert_eq!(review["policy_current"], false);
    let body = text(&dir, &["scan"], None);
    assert!(body.contains("Revision label only"));
    assert!(body.contains("Selection tiny.gguf"));
    assert!(body.contains("Profile selected-gguf-v1"));
}

fn filtered(dir: &TempDir, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path().canonicalize().unwrap())
        .args([
            "discovery-inbox",
            "--config",
            "config.toml",
            "--snapshot",
            "one",
            "--snapshot",
            "two",
            "--json",
        ])
        .args(flags)
        .output()
        .unwrap()
}

#[test]
fn exact_tasks_filter_groups_without_hiding_disagreement_or_inventing_tags() {
    let dir = vault();
    let mut text = row("a", Some("a"));
    text["pipeline_tag"] = json!("text-generation");
    let mut vision = row("b", Some("b"));
    vision["pipeline_tag"] = json!("image-text-to-text");
    let mut malformed = row("c", None);
    malformed["pipeline_tag"] = json!("text-\ngeneration");
    save(
        &dir,
        "one",
        &scan("created", vec![text.clone(), vision, malformed]),
    );
    text["pipeline_tag"] = json!("translation");
    text["private"] = true.into();
    save(&dir, "two", &scan("modified", vec![text, row("d", None)]));
    let select = |flags: &[&str]| -> Value {
        let out = filtered(&dir, flags);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let result = select(&["--pipeline-tag", "text-generation"]);
    assert_eq!(result["excluded_entries"], 3);
    assert_eq!(result["filtered_rows"], 0);
    assert_eq!(result["observed_rows"], 5);
    assert_eq!(result["entries"][0]["access_flags_disagree"], true);
    assert_eq!(
        result["entries"][0]["observations"][1]["pipeline_tag"],
        "translation"
    );
    assert_eq!(
        select(&["--untagged"])["entries"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        select(&[
            "--pipeline-tag",
            "text-generation",
            "--pipeline-tag",
            "translation",
            "--untagged"
        ])["excluded_entries"],
        1
    );
    assert_eq!(select(&["--pipeline-tag", "text"])["excluded_entries"], 4);
    reject(
        filtered(&dir, &["--pipeline-tag", "text generation"]),
        "invalid_usage",
    );
    reject(
        filtered(&dir, &["--pipeline-tag", "a"].repeat(17)),
        "invalid_usage",
    );
}

#[test]
fn unrecorded_uses_the_exact_pin_and_keeps_unknown_revisions() {
    let dir = vault();
    let db = rusqlite::Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap();
    db.execute("INSERT INTO custody (plan_id,repo_id,resolved_revision,provenance,volume_label,relative_dir,manifest)
         VALUES (?1,'example/same',?2,?3,'primary','not-mounted','[]')",
         rusqlite::params!["a".repeat(64),"1".repeat(40),PROVENANCE_LOCAL_UPSTREAM]).unwrap();
    drop(db);
    save(
        &dir,
        "one",
        &scan(
            "created",
            vec![row("same", Some("1")), row("unknown", None)],
        ),
    );
    save(&dir, "two", &scan("modified", vec![row("same", Some("2"))]));
    let out = filtered(&dir, &["--unrecorded"]);
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["excluded_entries"], 1);
    assert_eq!(report["entries_with_custody"], 0);
    assert_eq!(report["entries"][0]["commit"], "2".repeat(40));
    assert_eq!(report["entries"][0]["multiple_commits"], true);
    assert_eq!(report["entries"][1]["commit"], Value::Null);
    assert_eq!(report["entries"].as_array().unwrap().len(), 2);
}
