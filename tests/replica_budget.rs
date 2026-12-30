//! Size recorded payloads with no bundle files or mounted model volumes.
use modelprepper::{Config, config::Volume, vault};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

fn configured() -> TempDir {
    let dir = TempDir::new().unwrap();
    let mut config = Config::default_for("catalog".into(), "models".into());
    for label in ["backup", "spare"] {
        config.volumes.push(Volume {
            label: label.into(),
            path: label.into(),
        });
    }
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

fn original(db: &Connection, id: &str, manifest: Value) {
    db.execute("INSERT INTO custody (plan_id,repo_id,resolved_revision,provenance,volume_label,relative_dir,manifest)
        VALUES (?1,'example/tiny',?2,?3,'primary','offline',?4)",
        params![id.repeat(64),id.repeat(40),vault::PROVENANCE_LOCAL_UPSTREAM,manifest.to_string()]).unwrap();
}

fn run(dir: &TempDir, bytes: Option<u64>, json: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path().canonicalize().unwrap())
        .args(["replica-budget", "--config", "config.toml"])
        .env("MODELPREPPER_TEXT", "1");
    if let Some(bytes) = bytes {
        cmd.arg("--available-bytes").arg(bytes.to_string());
    }
    if json {
        cmd.arg("--json");
    }
    cmd.output().unwrap()
}

fn report(dir: &TempDir, bytes: Option<u64>) -> Value {
    let output = run(dir, bytes, true);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["schema_version"], 1);
    for key in [
        "network_contact",
        "vault_mutated",
        "transfer_authorized",
        "payloads_verified",
        "physical_independence_checked",
    ] {
        assert_eq!(result[key], false);
    }
    assert_eq!(result.get("workspace_bytes"), Some(&Value::Null));
    result
}

fn reject(dir: &TempDir, code: &str) {
    let output = run(dir, None, true);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

#[test]
fn counts_first_copies_separately_from_copy_health_without_mounts() {
    let dir = configured();
    let db = init(&dir);
    for id in ["d", "b", "a", "c"] {
        original(&db, id, json!([{"size_bytes":7},{"size_bytes":5}]));
    }
    db.execute(
        "INSERT INTO protected_plans (plan_id,reason) VALUES (?1,'private reason')",
        ["a".repeat(64)],
    )
    .unwrap();
    for (id, volume) in [("b", "backup"), ("b", "spare"), ("c", "spare")] {
        db.execute("INSERT INTO replicas SELECT plan_id,?2,relative_dir,manifest FROM custody WHERE plan_id=?1",
            params![id.repeat(64),volume]).unwrap();
    }
    for (id, kind, volume, status) in [
        ("a", "custody", "primary", "verified"),
        ("a", "replica", "spare", "verified"), // stale, absent replica
        ("b", "replica", "backup", "verified"),
        ("c", "replica", "backup", "verified"), // wrong volume
        ("c", "replica", "spare", "damaged"),
        ("d", "custody", "primary", "damaged"),
    ] {
        db.execute("INSERT INTO verification_history (copy_kind,plan_id,volume_label,last_verified_at,status)
          VALUES (?1,?2,?3,1,?4)",params![kind,id.repeat(64),volume,status]).unwrap();
    }
    drop(db);
    for volume in ["models", "backup", "spare"] {
        fs::rename(
            dir.path().join(volume),
            dir.path().join(format!("{volume}-away")),
        )
        .unwrap();
    }
    let path = dir.path().join("catalog/catalog.sqlite3");
    let before = fs::read(&path).unwrap();
    let result = report(&dir, Some(24));
    assert_eq!(result["recorded_originals"], 4);
    assert_eq!(result["originals_without_backup"], 2);
    assert_eq!(result["originals_without_verified_replica"], 3);
    assert_eq!(result["unmeasured_originals"], 0);
    assert_eq!(result["required_payload_bytes"], 24);
    assert_eq!(result["known_payload_bytes"], 24);
    assert_eq!(result["fits_payload"], true);
    assert_eq!(result["shortfall_bytes"], 0);
    let replacements = &result["verified_replica_budget"];
    assert_eq!(replacements["required_payload_bytes"], 36);
    assert_eq!(replacements["shortfall_bytes"], 12);
    assert_eq!(replacements["fits_payload"], false);
    let entries = &result["entries"];
    assert_eq!(entries[0]["plan_id"], "a".repeat(64));
    assert_eq!(entries[0]["protected"], true);
    assert_eq!(entries[0]["needs_first_replica"], true);
    assert_eq!(entries[0]["original_status"], "verified");
    assert_eq!(entries[0]["latest_verified_replica_at"], Value::Null);
    assert_eq!(entries[0]["latest_verified_replica_volume"], Value::Null);
    assert_eq!(entries[1]["verified_replicas"], 1);
    assert_eq!(entries[1]["unverified_replicas"], 1);
    assert_eq!(entries[1]["latest_verified_replica_volume"], "backup");
    assert_eq!(
        entries[1]["latest_verified_replica_at"],
        "1970-01-01T00:00:01Z"
    );
    assert_eq!(entries[2]["damaged_replicas"], 1);
    assert_eq!(entries[2]["needs_first_replica"], false);
    assert_eq!(entries[2]["verified_replicas"], 0);
    assert_eq!(entries[2]["latest_verified_replica_volume"], Value::Null);
    assert_eq!(entries[3]["original_status"], "damaged");
    assert!(!result.to_string().contains("private reason"));
    let short = report(&dir, Some(23));
    assert_eq!(short["fits_payload"], false);
    assert_eq!(short["shortfall_bytes"], 1);
    let text = run(&dir, Some(10), false);
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("short") && text.contains("protected") && text.contains("damaged"));
    assert!(text.contains("Latest verified replica  backup  1970-01-01T00:00:01Z"));
    assert_eq!(before, fs::read(path).unwrap());
    assert!(!dir.path().join("models").exists());
}

#[test]
fn verified_coverage_handles_unknown_sizes_ties_and_later_damage() {
    let dir = configured();
    let db = init(&dir);
    original(&db, "a", json!([]));
    for volume in ["spare", "backup"] {
        db.execute(
            "INSERT INTO replicas SELECT plan_id,?1,relative_dir,manifest FROM custody",
            [volume],
        )
        .unwrap();
    }
    let result = report(&dir, Some(0));
    assert_eq!(result["fits_payload"], true);
    assert_eq!(result["verified_replica_budget"]["unmeasured_originals"], 1);
    for key in ["required_payload_bytes", "fits_payload", "shortfall_bytes"] {
        assert_eq!(
            result["verified_replica_budget"].get(key),
            Some(&Value::Null)
        );
    }
    db.execute(
        "INSERT INTO verification_history (copy_kind,plan_id,volume_label,last_verified_at,status)
        SELECT 'replica',plan_id,volume_label,60,'verified' FROM replicas",
        [],
    )
    .unwrap();
    let result = report(&dir, Some(0));
    assert_eq!(result["verified_replica_budget"]["fits_payload"], true);
    assert_eq!(
        result["entries"][0]["latest_verified_replica_volume"],
        "backup"
    );
    db.execute(
        "UPDATE verification_history SET last_verified_at=120 WHERE volume_label='spare'",
        [],
    )
    .unwrap();
    let result = report(&dir, None);
    assert_eq!(
        result["entries"][0]["latest_verified_replica_volume"],
        "spare"
    );
    assert_eq!(
        result["entries"][0]["latest_verified_replica_at"],
        "1970-01-01T00:02:00Z"
    );
    db.execute(
        "UPDATE verification_history SET status='damaged' WHERE volume_label='spare'",
        [],
    )
    .unwrap();
    let result = report(&dir, None);
    assert_eq!(
        result["entries"][0]["latest_verified_replica_volume"],
        "backup"
    );
    assert_eq!(
        result["entries"][0]["latest_verified_replica_at"],
        "1970-01-01T00:01:00Z"
    );
}

#[test]
fn two_spellings_of_one_volume_identity_cannot_establish_two_volumes() {
    let dir = configured();
    let db = init(&dir);
    db.execute("UPDATE volumes SET id = (SELECT replace(id, '-', '') FROM volumes WHERE label='primary') WHERE label='backup'", []).unwrap();
    reject(&dir, "invalid_catalog");
}

#[test]
fn missing_sizes_never_create_a_false_fit() {
    let dir = configured();
    let db = init(&dir);
    original(&db, "a", json!([{"size_bytes":20}]));
    original(&db, "b", json!([]));
    original(&db, "c", json!([{"size_bytes":2},{}]));
    original(&db, "d", json!([{"size_bytes":u64::MAX},{"size_bytes":1}]));
    original(&db, "e", json!([[2]]));
    drop(db);
    let result = report(&dir, Some(100));
    assert_eq!(result["known_payload_bytes"], 20);
    assert_eq!(result["unmeasured_originals"], 4);
    for key in ["required_payload_bytes", "fits_payload", "shortfall_bytes"] {
        assert_eq!(result.get(key), Some(&Value::Null));
    }
    let text = run(&dir, Some(100), false);
    assert!(
        String::from_utf8(text.stdout)
            .unwrap()
            .contains("fit unknown")
    );
}

#[test]
fn empty_vault_and_zero_length_file_are_measurable_without_assuming_a_budget() {
    let dir = configured();
    let db = init(&dir);
    let result = report(&dir, None);
    assert_eq!(result["entries"], json!([]));
    assert_eq!(result["required_payload_bytes"], 0);
    assert_eq!(result.get("fits_payload"), Some(&Value::Null));
    original(&db, "a", json!([{"size_bytes":0}]));
    drop(db);
    assert_eq!(report(&dir, Some(0))["fits_payload"], true);
}

#[test]
fn refuses_overflow_and_impossible_replica_placement() {
    let dir = configured();
    let db = init(&dir);
    original(&db, "a", json!([{"size_bytes":u64::MAX}]));
    original(&db, "b", json!([{"size_bytes":1}]));
    reject(&dir, "size_overflow");
    // Both first copies now exist. Full replacements still overflow.
    db.execute(
        "INSERT INTO replicas SELECT plan_id,'backup',relative_dir,manifest FROM custody",
        [],
    )
    .unwrap();
    reject(&dir, "size_overflow");
    db.execute(
        "INSERT INTO replicas SELECT plan_id,volume_label,relative_dir,manifest FROM custody",
        [],
    )
    .unwrap();
    drop(db);
    reject(&dir, "invalid_catalog");
}

#[test]
fn inspection_never_initializes_or_upgrades_a_catalog() {
    let dir = configured();
    reject(&dir, "vault_not_initialized");
    assert!(!dir.path().join("catalog").exists());
    let db = init(&dir);
    db.pragma_update(None, "user_version", 11).unwrap();
    reject(&dir, "catalog_upgrade_required");
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        11
    );
}

#[test]
fn optional_alert_subset_fits_together_and_disappears_when_access_returns() {
    let dir = configured();
    let db = init(&dir);
    for (id, size) in [
        ("a", 11),
        ("b", 4),
        ("c", 4),
        ("d", 1),
        ("e", 1),
        ("f", 1),
        ("0", 1),
    ] {
        original(&db, id, json!([{"size_bytes":size}]));
        if id != "d" {
            db.execute("INSERT INTO verification_history (copy_kind,plan_id,volume_label,last_verified_at,status)
                VALUES ('custody',?1,'primary',1,?2)",
                params![id.repeat(64), if id == "e" {"damaged"} else {"verified"}]).unwrap();
        }
    }
    db.execute(
        "UPDATE custody SET repo_id='other/model' WHERE plan_id=?1",
        ["0".repeat(64)],
    )
    .unwrap();
    db.execute("INSERT INTO replicas SELECT plan_id,'spare',relative_dir,manifest FROM custody WHERE plan_id=?1",
        ["f".repeat(64)]).unwrap();
    drop(db);
    let normal = report(&dir, Some(100));
    assert_eq!(normal["open_alert_originals_without_backup"], 0);
    assert_eq!(normal["suggested_plan_ids"], json!([]));
    let db = Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap();
    db.execute_batch(
        "INSERT INTO upstream_events VALUES
        ('Example/TINY','main','access_restricted',1,1,1,NULL,'private'),
        ('example/tiny','old','revision_missing',1,1,1,NULL,'private'),
        ('other/model','main','repository_unavailable',1,1,1,2,'private');",
    )
    .unwrap();
    drop(db);
    let result = report(&dir, Some(8));
    let text = String::from_utf8(run(&dir, Some(8), false).stdout).unwrap();
    assert!(text.contains("Optional subset within allowance"));
    assert!(text.contains(&format!("example/tiny  4 B (4 B)  {}", "b".repeat(64))));
    assert_eq!(result["open_alert_originals_without_backup"], 5);
    assert_eq!(result["open_alert_budget"]["required_payload_bytes"], 21);
    assert_eq!(result["open_alert_budget"]["shortfall_bytes"], 13);
    assert_eq!(
        result["suggested_plan_ids"],
        json!(["b".repeat(64), "c".repeat(64)])
    );
    assert_eq!(
        report(&dir, Some(7))["suggested_plan_ids"],
        json!(["b".repeat(64)])
    );
    assert_eq!(report(&dir, Some(0))["suggested_plan_ids"], json!([]));
    assert_eq!(report(&dir, None)["suggested_plan_ids"], Value::Null);
    assert!(!result.to_string().contains("private"));
    let db = Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap();
    db.execute(
        "UPDATE custody SET manifest='[]' WHERE plan_id=?1",
        ["b".repeat(64)],
    )
    .unwrap();
    drop(db);
    let unknown = report(&dir, Some(8));
    assert_eq!(
        unknown["open_alert_budget"]["required_payload_bytes"],
        Value::Null
    );
    assert_eq!(unknown["suggested_plan_ids"], json!(["c".repeat(64)]));
    let db = Connection::open(dir.path().join("catalog/catalog.sqlite3")).unwrap();
    db.execute("UPDATE upstream_events SET cleared_at=3", [])
        .unwrap();
    drop(db);
    assert_eq!(report(&dir, Some(100))["suggested_plan_ids"], json!([]));
}
