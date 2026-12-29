//! Real status invocations matching the two widget actions.
use modelprepper::{Config, vault};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const CONFIG: &str = "config with spaces ; $(unused).toml";

fn fixture() -> (TempDir, Config) {
    let dir = TempDir::new().unwrap();
    let cfg = Config::default_for("catalog".into(), "models".into());
    let path = dir.path().join(CONFIG);
    fs::write(&path, toml::to_string(&cfg).unwrap()).unwrap();
    (dir, vault::locate(&cfg, &path).unwrap())
}

fn status(dir: &TempDir, json: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path().canonicalize().unwrap())
        .args(["status", "--inspect-only"])
        .env("MODELPREPPER_TEXT", "1");
    if json {
        cmd.arg("--json");
    }
    cmd.args(["--config", CONFIG]).output().unwrap()
}

fn expect_error(dir: &TempDir, code: &str) {
    assert_code(status(dir, true), code);
}

fn assert_code(out: Output, code: &str) {
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

fn inspect_report(dir: &TempDir, name: &str, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path().canonicalize().unwrap())
        .args([name, "--config", CONFIG, "--inspect-only", "--json"])
        .args(extra)
        .output()
        .unwrap()
}

const REPORTS: [&str; 4] = ["brief", "cluster", "settings", "alerts"];

#[test]
fn inspection_refuses_setting_changes_before_writing() {
    let (dir, cfg) = fixture();
    let path = dir.path().join(CONFIG);
    let before = fs::read(&path).unwrap();
    for args in [&["set", "quota", "400GB"][..], &["preset", "prepared"]] {
        assert_code(inspect_report(&dir, "settings", args), "invalid_usage");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!cfg.catalog_path.exists());
    }
    let out = inspect_report(&dir, "add", &["publisher/model", "--review"]);
    assert_code(out, "invalid_usage");
    assert!(!cfg.catalog_path.exists());
}

#[test]
fn inspection_never_creates_or_migrates_the_catalog() {
    let (dir, cfg) = fixture();
    expect_error(&dir, "vault_not_initialized");
    for name in REPORTS {
        assert_code(inspect_report(&dir, name, &[]), "vault_not_initialized");
    }
    assert!(!cfg.catalog_path.exists());
    vault::initialize(&cfg).unwrap();
    let path = cfg.catalog_path.join("catalog.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 11).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    expect_error(&dir, "catalog_upgrade_required");
    assert_code(
        inspect_report(&dir, "add", &["publisher/model"]),
        "catalog_upgrade_required",
    );
    for name in REPORTS {
        assert_code(inspect_report(&dir, name, &[]), "catalog_upgrade_required");
    }
    assert!(!status(&dir, false).status.success());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        Connection::open(&path)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        11
    );
}

#[test]
fn inspection_leaves_interrupted_volume_registration_for_a_writable_open() {
    let (dir, cfg) = fixture();
    vault::initialize(&cfg).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = root.join(CONFIG);
    let backup = root.join("backup");
    fs::create_dir(&backup).unwrap();
    let preview = vault::register_volume(&config, "backup", &backup, None).unwrap();
    let path = cfg.catalog_path.join("catalog.sqlite3");
    // Interrupt only the final transaction, after the marker and configuration
    // have been saved. Remove the fault before either inspection.
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER stop_registration BEFORE INSERT ON volumes
             BEGIN SELECT RAISE(ABORT, 'interrupted registration'); END;",
        )
        .unwrap();
    let error = vault::register_volume(&config, "backup", &backup, Some(&preview.confirmation))
        .unwrap_err();
    assert_eq!(error.code, "catalog_failed");
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER stop_registration")
        .unwrap();

    let before = fs::read(&path).unwrap();
    expect_error(&dir, "volume_configuration_changed");
    assert_code(
        inspect_report(&dir, "add", &["publisher/model"]),
        "volume_configuration_changed",
    );
    for name in REPORTS {
        let out = inspect_report(&dir, name, &[]);
        if matches!(name, "alerts" | "brief") {
            assert_code(out, "volume_configuration_changed");
        } else {
            assert!(out.status.success(), "{name}: {out:?}");
        }
    }
    assert!(!status(&dir, false).status.success());
    assert_eq!(fs::read(&path).unwrap(), before);

    // A normal open must still find the verified intent and finish it.
    let updated = Config::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    let report = vault::status(&vault::locate(&updated, &config).unwrap()).unwrap();
    assert_eq!(report.volumes.len(), 2);
    assert!(
        report
            .volumes
            .iter()
            .all(|volume| volume.state == "mounted")
    );
    assert!(status(&dir, true).status.success());
}

#[test]
fn inspection_preserves_status_shape_and_catalog_bytes_and_respects_writer() {
    let (dir, cfg) = fixture();
    vault::initialize(&cfg).unwrap();
    let path = cfg.catalog_path.join("catalog.sqlite3");
    let before = fs::read(&path).unwrap();
    let config = fs::read(dir.path().join(CONFIG)).unwrap();
    for name in REPORTS {
        let out = inspect_report(&dir, name, &[]);
        assert!(out.status.success(), "{name}: {out:?}");
        assert!(
            serde_json::from_slice::<Value>(&out.stdout)
                .unwrap()
                .is_object()
        );
    }
    let out = status(&dir, true);
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["state"], "ready");
    assert_eq!(report["volumes"][0]["state"], "mounted");
    assert!(status(&dir, false).status.success());
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(cfg.catalog_path.join("writer.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    expect_error(&dir, "writer_busy");
    for name in REPORTS {
        assert_code(inspect_report(&dir, name, &[]), "writer_busy");
    }
    drop(lock);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(dir.path().join(CONFIG)).unwrap(), config);
}
