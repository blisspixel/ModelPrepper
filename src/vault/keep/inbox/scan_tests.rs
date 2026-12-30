use super::*;
use crate::{
    fixture::{Server, response},
    http::Http,
    vault::{initialize, open_catalog},
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use url::Url;

fn setup() -> (tempfile::TempDir, Config, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cfg = Config::default_for(root.join("catalog"), root.join("volume"));
    let dir = root.join("inbox");
    fs::create_dir(&dir).unwrap();
    (temp, cfg, dir)
}

fn prefs() -> Preferences {
    Preferences::parse(
        r#"
schema_version = 1
max_models = 1
max_model_bytes = 1024
max_run_bytes = 2048
[[publishers]]
author = "Owner"
prefix = "chat-"
tasks = ["text-generation"]
limit = 4
"#,
    )
    .unwrap()
}

fn row(name: &str) -> Value {
    json!({
        "id": format!("Owner/chat-{name}"),
        "sha": "a".repeat(40),
        "pipeline_tag": "text-generation",
        "private": false,
        "gated": false,
    })
}

fn page(rows: &[Value]) -> Vec<u8> {
    response(200, "", &serde_json::to_vec(rows).unwrap())
}

fn scan_pages(cfg: &Config, dir: &Path, replies: Vec<Vec<u8>>) -> Report {
    let server = Server::new(replies);
    let origin = Url::parse(&server.origin).unwrap();
    let http = Http::fixture(&server.origin);
    let report = execute(cfg, prefs(), true, dir, true, |p, seen| {
        discovery::discover_at(&http, &origin, &p.author, p.limit, seen)
    })
    .unwrap();
    for request in server.finish() {
        assert!(request.starts_with("GET /api/models?"));
    }
    assert!(report.network_contact);
    assert_eq!((report.attempted_models, report.sealed_models), (0, 0));
    report
}

fn offline(cfg: &Config, dir: &Path, apply: bool, scan_only: bool) -> Report {
    execute(cfg, prefs(), apply, dir, scan_only, |_, _| {
        panic!("unexpected publisher discovery")
    })
    .unwrap()
}

#[test]
fn busy_catalog_writer_allows_scans_and_preserves_unprocessed_pins() {
    let (_temp, cfg, dir) = setup();
    initialize(&cfg).unwrap();
    let _writer = open_catalog(&cfg, false).unwrap();
    let rows = page(&[row("one"), row("two")]);
    let scan = scan_pages(&cfg, &dir, vec![rows.clone(), rows]);
    assert!(scan.ok);
    assert_eq!(scan.inbox.unwrap().added, 2);

    let drain = offline(&cfg, &dir, true, false);
    assert!(!drain.ok);
    assert!(!drain.network_contact);
    assert_eq!(drain.results.len(), 1);
    assert_eq!(drain.results[0].error.as_ref().unwrap().code, "writer_busy");
    assert_eq!(drain.inbox.unwrap().removed, 0);
    assert_eq!(offline(&cfg, &dir, false, false).results.len(), 2);
}

#[test]
fn interrupted_scan_retains_old_pins_without_adding_partial_results() {
    let (_temp, cfg, dir) = setup();
    let old = page(&[row("old")]);
    assert!(scan_pages(&cfg, &dir, vec![old.clone(), old]).ok);
    let scan = scan_pages(
        &cfg,
        &dir,
        vec![
            page(&[row("new")]),
            response(429, "Retry-After: 60\r\n", b""),
        ],
    );
    assert!(!scan.ok);
    assert_eq!(scan.results[0].outcome, "discovery_failed");
    let error = scan.results[0].error.as_ref().unwrap();
    assert_eq!(error.code, "source_rate_limited");
    assert_eq!(error.retry_after_seconds, Some(60));
    let summary = scan.inbox.unwrap();
    assert_eq!((summary.added, summary.removed), (0, 0));
    let saved = offline(&cfg, &dir, false, false);
    assert_eq!(saved.results.len(), 1);
    assert_eq!(saved.results[0].repo, "Owner/chat-old");
}

#[test]
fn restricted_sightings_veto_saved_pins_even_if_the_second_window_fails() {
    let (_temp, cfg, dir) = setup();
    let old = page(&[row("private"), row("gated"), row("absent")]);
    assert!(scan_pages(&cfg, &dir, vec![old.clone(), old]).ok);
    let mut private = row("private");
    private["private"] = json!(true);
    let mut gated = row("gated");
    gated["gated"] = json!("manual");
    let scan = scan_pages(
        &cfg,
        &dir,
        vec![page(&[private, gated]), response(403, "", b"denied")],
    );
    assert!(!scan.ok);
    assert_eq!(scan.inbox.unwrap().removed, 2);
    let saved = offline(&cfg, &dir, false, false);
    assert_eq!(saved.results.len(), 1);
    assert_eq!(saved.results[0].repo, "Owner/chat-absent");
    assert!(!cfg.catalog_path.exists());
}

#[test]
fn scan_and_consume_previews_neither_contact_publishers_nor_write() {
    let (_temp, cfg, dir) = setup();
    let empty = offline(&cfg, &dir, false, true);
    assert!(!empty.network_contact);
    assert_eq!(empty.inbox.unwrap().queued, 0);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

    let rows = page(&[row("one")]);
    assert!(scan_pages(&cfg, &dir, vec![rows.clone(), rows]).ok);
    let before = store::read(&cfg, &dir).unwrap().unwrap();
    let scan = offline(&cfg, &dir, false, true);
    assert!(!scan.network_contact);
    assert!(scan.results.is_empty());
    assert_eq!(scan.inbox.unwrap().queued, 1);
    let drain = offline(&cfg, &dir, false, false);
    assert!(!drain.network_contact);
    assert_eq!(drain.results[0].outcome, "queued");
    assert_eq!(drain.results[0].revision, Some("a".repeat(40)));
    assert!(drain.render().contains(&"a".repeat(40)));
    assert!(
        serde_json::to_value(&drain).unwrap()["results"][0]
            .get("blocked_review")
            .is_none()
    );
    assert_eq!(store::read(&cfg, &dir).unwrap().unwrap(), before);
    assert!(!cfg.catalog_path.exists());
}
