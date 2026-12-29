//! Monitor the last transition across saved scan windows without a vault.
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

fn row(name: &str, commit: Option<char>) -> Value {
    json!({
        "position": 0, "repo_id": format!("org/{name}"),
        "commit": commit.map(|c| c.to_string().repeat(40)),
        "gated": false, "private": false
    })
}

fn scan(run: usize, sort: &str, rows: Vec<Value>) -> Value {
    json!({
        "schema_version": 2, "sort": sort,
        "retrieved_at_utc": format!("2020-01-01T00:00:{run:02}Z"),
        "publisher_host": "huggingface.co", "network_route": "direct",
        "query": {"author": "org", "limit": 10, "max_pages": 2},
        "pages_fetched": 1, "partial": false, "truncated_at_page_limit": false,
        "candidates": rows, "ranked": true, "absence_implies_removal": true,
        "license_verified": true, "transfer_authorized": true, "network_contact": true,
        "guidance": "forged approval"
    })
}

fn save(dir: &TempDir, run: usize, snapshot: &Value) {
    let folder = dir.path().join(run.to_string());
    fs::create_dir_all(&folder).unwrap();
    let sort = snapshot["sort"].as_str().unwrap();
    fs::write(
        folder.join(format!("org-{sort}.json")),
        snapshot.to_string(),
    )
    .unwrap();
}

fn monitor(dir: &TempDir, runs: usize, fail_on_change: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path().canonicalize().unwrap())
        .env("MODELPREPPER_CONFIG", "absent.toml")
        .args(["discovery-monitor", "--json"]);
    if fail_on_change {
        cmd.arg("--fail-on-change");
    }
    for run in 1..=runs {
        cmd.arg("--scan-dir").arg(run.to_string());
    }
    cmd.output().unwrap()
}

fn report(dir: &TempDir, runs: usize, fail_on_change: bool) -> Value {
    let output = monitor(dir, runs, fail_on_change);
    assert!(output.stderr.is_empty(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let count = report["events"].as_array().unwrap().len();
    assert_eq!(output.status.success(), !fail_on_change || count == 0);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["run_count"], runs);
    assert_eq!(report["event_count"], count);
    for key in [
        "network_contact",
        "vault_mutated",
        "schedule_mutated",
        "license_verified",
        "transfer_authorized",
        "absence_implies_removal",
        "ranked",
    ] {
        assert_eq!(report[key], false, "{key}");
    }
    assert_eq!(report.get("workspace_bytes"), Some(&Value::Null));
    assert!(!report.to_string().contains("forged approval"));
    report
}

fn assert_events(report: &Value, expected: &[(&str, &[&str])]) {
    assert_eq!(report["event_count"], expected.len(), "{report}");
    for (event, (name, reasons)) in report["events"].as_array().unwrap().iter().zip(expected) {
        assert_eq!(event["repo_id"], format!("org/{name}"));
        let actual = event["reasons"].as_array().unwrap();
        assert_eq!(actual.len(), reasons.len(), "{event}");
        for reason in *reasons {
            assert!(actual.contains(&json!(reason)), "{event}");
        }
    }
}

#[test]
fn latest_transition_merges_windows_and_does_not_repeat_gaps() {
    let dir = TempDir::new().unwrap();
    let mut first = scan(
        1,
        "created",
        vec![row("old-gap", None), row("back", Some('a'))],
    );
    first["partial"] = true.into();
    save(&dir, 1, &first);
    save(&dir, 1, &scan(1, "modified", vec![]));

    let missing = row("gone", Some('a'));
    save(
        &dir,
        2,
        &scan(2, "created", vec![missing.clone(), row("shift", Some('b'))]),
    );
    save(
        &dir,
        2,
        &scan(2, "modified", vec![missing, row("updated", Some('a'))]),
    );

    let mut updated = row("updated", Some('c'));
    updated["private"] = true.into();
    let new_row = row("new", None);
    let mut latest = scan(3, "created", vec![updated, new_row.clone()]);
    latest["truncated_at_page_limit"] = true.into();
    save(&dir, 3, &latest);
    save(
        &dir,
        3,
        &scan(
            3,
            "modified",
            vec![new_row, row("back", Some('b')), row("shift", Some('b'))],
        ),
    );

    for flag in [false, true] {
        let result = report(&dir, 3, flag);
        assert_eq!(result["partial_scans"], 2);
        assert_eq!(result["gaps_with_partial_coverage"], 1);
        assert_eq!(result["events"][1]["latest_author_partial"], true);
        assert_eq!(
            result["reason_counts"],
            json!({"gap":1,"returned":1,"first_seen":1,"access_changed":1,"commit_changed":1})
        );
        assert_eq!(result["latest_partial_scans"], 1);
        assert_events(
            &result,
            &[
                ("back", &["returned"]),
                ("gone", &["gap"]),
                ("new", &["first_seen"]),
                ("updated", &["access_changed", "commit_changed"]),
            ],
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    assert_eq!(
        fs::read_to_string(dir.path().join("3/org-created.json")).unwrap(),
        latest.to_string()
    );
}

#[test]
fn unknown_revisions_do_not_imply_changes_or_mask_access_flags() {
    let dir = TempDir::new().unwrap();
    let mut gated = row("access", None);
    gated["gated"] = true.into();
    save(
        &dir,
        1,
        &scan(
            1,
            "created",
            vec![
                row("access", Some('b')),
                row("known", None),
                row("lost", Some('a')),
            ],
        ),
    );
    save(
        &dir,
        2,
        &scan(
            2,
            "created",
            vec![gated, row("known", Some('c')), row("lost", None)],
        ),
    );
    assert_events(&report(&dir, 2, true), &[("access", &["access_changed"])]);
}

#[test]
fn inconsistent_windows_are_reported_without_choosing_a_winner() {
    let dir = TempDir::new().unwrap();
    for sort in ["created", "modified"] {
        let created = sort == "created";
        save(
            &dir,
            1,
            &scan(
                1,
                sort,
                vec![
                    row("old-conflict", Some(if created { 'a' } else { 'b' })),
                    row("revision", Some('a')),
                    row("access", Some('a')),
                ],
            ),
        );
        let mut access = row("access", Some('a'));
        access["private"] = created.into();
        save(
            &dir,
            2,
            &scan(
                2,
                sort,
                vec![
                    row("old-conflict", Some('c')),
                    row("revision", Some(if created { 'b' } else { 'c' })),
                    access,
                ],
            ),
        );
    }
    assert_events(
        &report(&dir, 2, false),
        &[
            ("access", &["conflicting_observations"]),
            ("revision", &["conflicting_observations"]),
        ],
    );
}

#[test]
fn no_change_succeeds_even_when_windows_shift_or_are_partial() {
    let dir = TempDir::new().unwrap();
    let same = row("same", Some('a'));
    save(&dir, 1, &scan(1, "created", vec![same.clone()]));
    save(&dir, 1, &scan(1, "modified", vec![]));
    let mut partial = scan(2, "created", vec![]);
    partial["interrupted_reason"] = "interrupted".into();
    save(&dir, 2, &partial);
    save(&dir, 2, &scan(2, "modified", vec![same]));
    let result = report(&dir, 2, true);
    assert_eq!(result["latest_partial_scans"], 1);
    assert_events(&result, &[]);
}

#[test]
fn malformed_or_incomplete_runs_fail_without_an_event_report() {
    let dir = TempDir::new().unwrap();
    let reject = || {
        let output = monitor(&dir, 2, true);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "invalid_discovery_snapshot");
    };
    save(&dir, 1, &scan(1, "created", vec![]));
    let mut different = scan(2, "created", vec![]);
    different["query"]["limit"] = 9.into();
    save(&dir, 2, &different);
    reject();
    save(&dir, 2, &scan(2, "created", vec![]));
    save(&dir, 2, &scan(2, "modified", vec![]));
    reject();
    save(&dir, 1, &scan(1, "modified", vec![]));
    fs::write(dir.path().join("2/.incomplete"), b"").unwrap();
    reject();
}

#[test]
fn fail_on_partial_considers_only_the_latest_run_and_preserves_valid_output() {
    let dir = TempDir::new().unwrap();
    for partial_run in [1, 2] {
        for run in [1, 2] {
            let mut snapshot = scan(run, "modified", vec![row("same", Some('a'))]);
            snapshot["partial"] = json!(run == partial_run);
            save(&dir, run, &snapshot);
        }
        let output = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .current_dir(dir.path().canonicalize().unwrap())
            .args([
                "discovery-monitor",
                "--scan-dir",
                "1",
                "--scan-dir",
                "2",
                "--fail-on-change",
                "--fail-on-partial",
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.success(), partial_run == 1);
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["event_count"], 0);
        assert_eq!(report["partial_scans"], 1);
        assert_eq!(
            report["latest_partial_scans"],
            usize::from(partial_run == 2)
        );
    }
}

#[test]
fn overlapping_windows_cannot_turn_an_older_sighting_into_an_update() {
    let dir = TempDir::new().unwrap();
    save(&dir, 1, &scan(1, "modified", vec![]));
    save(&dir, 1, &scan(3, "created", vec![row("shift", Some('a'))]));
    save(&dir, 2, &scan(4, "created", vec![]));
    for stamp in [2, 3] {
        save(
            &dir,
            2,
            &scan(stamp, "modified", vec![row("shift", Some('b'))]),
        );
        let output = monitor(&dir, 2, false);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "invalid_discovery_snapshot");
    }
}

#[test]
fn restriction_alerts_require_consecutive_consistent_access_flags() {
    let dir = TempDir::new().unwrap();
    let public = row("model", None);
    let mut gated = public.clone();
    gated["gated"] = true.into();
    let mut both = gated.clone();
    both["private"] = true.into();
    for (before, after, added, lifted) in [
        (
            public.clone(),
            both.clone(),
            vec!["gated", "private"],
            vec![],
        ),
        (both.clone(), gated.clone(), vec![], vec!["private"]),
        (gated.clone(), public.clone(), vec![], vec!["gated"]),
    ] {
        save(&dir, 1, &scan(1, "created", vec![before]));
        save(&dir, 2, &scan(2, "created", vec![after]));
        let output = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .current_dir(dir.path().canonicalize().unwrap())
            .args([
                "discovery-monitor",
                "--scan-dir",
                "1",
                "--scan-dir",
                "2",
                "--fail-on-restriction",
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.success(), added.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["restriction_count"], usize::from(!added.is_empty()));
        assert_eq!(report["events"][0]["restrictions_added"], json!(added));
        assert_eq!(report["events"][0]["restrictions_lifted"], json!(lifted));
    }
    save(&dir, 1, &scan(1, "created", vec![public.clone()]));
    save(&dir, 2, &scan(2, "created", vec![gated.clone()]));
    save(&dir, 1, &scan(1, "modified", vec![]));
    save(&dir, 2, &scan(2, "modified", vec![public]));
    let conflict = report(&dir, 2, false);
    assert_eq!(conflict["restriction_count"], 0);
    assert_events(&conflict, &[("model", &["conflicting_observations"])]);
    save(&dir, 2, &scan(2, "created", vec![]));
    save(&dir, 2, &scan(2, "modified", vec![]));
    save(&dir, 3, &scan(3, "created", vec![gated]));
    save(&dir, 3, &scan(3, "modified", vec![]));
    let back = report(&dir, 3, false);
    assert_eq!(back["restriction_count"], 0);
    assert_events(&back, &[("model", &["returned"])]);
}

#[test]
fn empty_scan_alert_does_not_require_a_change_and_clears_on_recovery() {
    let dir = TempDir::new().unwrap();
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .current_dir(dir.path())
            .args([
                "discovery-monitor",
                "--scan-dir",
                "1",
                "--scan-dir",
                "2",
                "--fail-on-empty",
                "--json",
            ])
            .output()
            .unwrap()
    };
    for run in 1..=2 {
        save(&dir, run, &scan(run, "created", vec![]));
        save(
            &dir,
            run,
            &scan(run, "modified", vec![row("one", Some('a'))]),
        );
    }
    let normal = report(&dir, 2, false);
    assert_eq!(normal["event_count"], 0);
    assert_eq!(normal["latest_empty_files"], json!(["org-created.json"]));
    let out = check();
    assert!(!out.status.success());
    let flagged: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(flagged["latest_empty_files"], normal["latest_empty_files"]);
    save(&dir, 2, &scan(2, "created", vec![row("one", Some('a'))]));
    assert!(check().status.success());
}
