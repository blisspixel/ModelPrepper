//! Offline discovery notifications for repositories in the owner's catalog.
use modelprepper::{Config, vault};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const CONFIG: &[&str] = &["--config", "config.toml"];
const ALERT: &[&str] = &["--config", "config.toml", "--fail-on-recorded-change"];

fn configured() -> TempDir {
    let dir = TempDir::new().unwrap();
    let config = Config::default_for("catalog".into(), "models".into());
    fs::write(
        dir.path().join("config.toml"),
        toml::to_string(&config).unwrap(),
    )
    .unwrap();
    dir
}

fn init(dir: &TempDir) -> Connection {
    let path = dir.path().join("config.toml");
    let config = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    vault::initialize(&vault::locate(&config, &path).unwrap()).unwrap();
    Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap()
}

fn review(db: &Connection) {
    let (vault_id, volume_id): (String, String) = db
        .query_row(
            "SELECT vault.id, volumes.id FROM vault, volumes WHERE volumes.label='primary'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let mut inventory: Value =
        serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    inventory["source"]["resolved_revision"] = "a".repeat(40).into();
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
}

fn original(db: &Connection, name: &str, rev: &str) {
    db.execute("INSERT INTO custody (plan_id,repo_id,resolved_revision,provenance,volume_label,relative_dir,manifest)
        VALUES (?1,?2,?3,?4,'primary','private-directory','[]')",
        params![rev.repeat(64),format!("example/{name}"),rev.repeat(40),vault::PROVENANCE_LOCAL_UPSTREAM]).unwrap();
}

fn row(name: &str, commit: Option<&str>) -> Value {
    json!({
        "position":0, "repo_id":format!("example/{name}"), "commit":commit.map(|s|s.repeat(40)),
        "gated":false,"private":false
    })
}

fn scan(dir: &TempDir, run: usize, sort: &str, rows: Vec<Value>) {
    let folder = dir.path().join(run.to_string());
    fs::create_dir_all(&folder).unwrap();
    let snapshot = json!({
        "schema_version":2, "sort":sort, "retrieved_at_utc":format!("2026-12-20T00:00:{run:02}Z"),
        "publisher_host":"huggingface.co","network_route":"direct",
        "query":{"author":"example","limit":10,"max_pages":2},
        "pages_fetched":1,"partial":false,"truncated_at_page_limit":false,
        "candidates":rows,"ranked":false,"absence_implies_removal":false,
        "license_verified":false,"transfer_authorized":false,"network_contact":true,
        "guidance":"saved snapshot"
    });
    fs::write(
        folder.join(format!("example-{sort}.json")),
        snapshot.to_string(),
    )
    .unwrap();
}

fn run(dir: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path().canonicalize().unwrap())
        .env("MODELPREPPER_CONFIG", "absent.toml")
        .args([
            "discovery-monitor",
            "--scan-dir",
            "1",
            "--scan-dir",
            "2",
            "--json",
        ])
        .args(args)
        .output()
        .unwrap()
}

fn report(dir: &TempDir, args: &[&str], success: bool) -> Value {
    let out = run(dir, args);
    assert_eq!(out.status.success(), success, "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    for flag in [
        "network_contact",
        "vault_mutated",
        "transfer_authorized",
        "schedule_mutated",
        "absence_implies_removal",
    ] {
        assert_eq!(report[flag], false, "{flag}");
    }
    report
}

fn catalog<'a>(report: &'a Value, repo: &str) -> &'a Value {
    report["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["repo_id"] == repo)
        .unwrap()
        .get("catalog")
        .unwrap()
}

#[test]
fn records_are_opt_in_and_only_matching_repositories_trip_the_exit_status() {
    let dir = configured();
    scan(&dir, 1, "created", vec![]);
    scan(&dir, 2, "created", vec![row("other", Some("a"))]);
    let plain = report(&dir, &[], true);
    assert_eq!(plain.get("recorded_event_count"), Some(&Value::Null));
    assert!(catalog(&plain, "example/other").is_null());
    let bad = run(&dir, &["--fail-on-recorded-change"]);
    assert!(!bad.status.success());
    assert!(bad.stdout.is_empty());
    assert!(!dir.path().join("catalog").exists());

    let db = init(&dir);
    review(&db);
    drop(db);
    let unrelated = report(&dir, ALERT, true);
    assert_eq!(unrelated["event_count"], 1);
    assert_eq!(unrelated["recorded_event_count"], 0);
    assert_eq!(
        catalog(&unrelated, "example/other"),
        &json!({
            "review_count":0,"original_count":0,"previous_pin_recorded":null,"current_pin_recorded":false
        })
    );

    // A review for a third pin still makes this repository worth monitoring.
    scan(&dir, 1, "created", vec![row("model", Some("b"))]);
    scan(
        &dir,
        2,
        "created",
        vec![row("model", Some("c")), row("other", Some("a"))],
    );
    let matched = report(&dir, ALERT, false);
    assert_eq!(matched["event_count"], 2);
    assert_eq!(matched["recorded_event_count"], 1);
    assert_eq!(
        catalog(&matched, "example/model"),
        &json!({
            "review_count":1,"original_count":0,"previous_pin_recorded":false,"current_pin_recorded":false
        })
    );
    let mut expected = report(&dir, CONFIG, true);
    assert!(expected.get("ok").is_none());
    expected["ok"] = json!(false);
    assert_eq!(matched, expected);
}

#[test]
fn exact_pins_match_reviews_and_originals_without_mounts_or_catalog_edits() {
    let dir = configured();
    let db = init(&dir);
    review(&db);
    original(&db, "model", "b");
    original(&db, "model", "c");
    original(&db, "gone", "d");
    drop(db);
    fs::rename(dir.path().join("models"), dir.path().join("unmounted")).unwrap();
    scan(
        &dir,
        1,
        "created",
        vec![row("model", Some("a")), row("gone", Some("d"))],
    );
    scan(&dir, 2, "created", vec![row("model", Some("b"))]);
    let path = dir.path().join("catalog/catalog.sqlite3");
    let before = fs::read(&path).unwrap();
    let result = report(&dir, ALERT, false);
    assert_eq!(result["recorded_event_count"], 2);
    assert_eq!(
        catalog(&result, "example/model"),
        &json!({
            "review_count":1,"original_count":2,"previous_pin_recorded":true,"current_pin_recorded":true
        })
    );
    assert_eq!(
        catalog(&result, "example/gone"),
        &json!({
            "review_count":0,"original_count":1,"previous_pin_recorded":true,"current_pin_recorded":null
        })
    );
    assert!(!result.to_string().contains("private-directory"));
    assert!(!result.to_string().contains("tiny.gguf"));
    assert_eq!(fs::read(path).unwrap(), before);
    assert!(!dir.path().join("models").exists());
}

#[test]
fn conflicting_and_unknown_observations_do_not_choose_a_catalog_pin() {
    let dir = configured();
    let db = init(&dir);
    original(&db, "model", "a");
    drop(db);
    for (sort, rev) in [("created", "a"), ("modified", "b")] {
        scan(&dir, 1, sort, vec![row("model", None)]);
        scan(&dir, 2, sort, vec![row("model", Some(rev))]);
    }
    let result = report(&dir, ALERT, false);
    assert_eq!(result["recorded_event_count"], 1);
    assert_eq!(
        catalog(&result, "example/model"),
        &json!({
            "review_count":0,"original_count":1,"previous_pin_recorded":null,"current_pin_recorded":null
        })
    );
}

#[test]
fn inspection_never_creates_or_migrates_the_catalog() {
    let dir = configured();
    scan(&dir, 1, "created", vec![]);
    scan(&dir, 2, "created", vec![row("model", Some("a"))]);
    let reject = |code: &str| {
        let out = run(&dir, CONFIG);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["error"]["code"], code);
    };
    reject("vault_not_initialized");
    assert!(!dir.path().join("catalog").exists());
    assert!(!dir.path().join("models").exists());
    let db = init(&dir);
    db.pragma_update(None, "user_version", 11).unwrap();
    reject("catalog_upgrade_required");
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        11
    );
}
