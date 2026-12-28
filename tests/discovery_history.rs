//! Offline publisher history through the public CLI.
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

fn candidate(name: &str, commit: Option<char>) -> Value {
    json!({
        "repo_id":format!("org/{name}"), "position":0,
        "commit":commit.map(|c| c.to_string().repeat(40)), "gated":false, "private":false
    })
}

fn scan(run: usize, sort: &str, candidates: Vec<Value>) -> Value {
    json!({
        "schema_version":2,"sort":sort,"retrieved_at_utc":format!("2020-01-01T12:00:{run:02}Z"),
        "publisher_host":"huggingface.co","network_route":"direct",
        "query":{"author":"org","limit":10,"max_pages":2},
        "pages_fetched":1,"partial":false,"truncated_at_page_limit":false,
        "candidates":candidates,"ranked":true,"absence_implies_removal":true,
        "license_verified":true,"transfer_authorized":true,"network_contact":true,
        "guidance":"forged approval"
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

fn history(dir: &TempDir, count: usize) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path().canonicalize().unwrap())
        .env("MODELPREPPER_CONFIG", "absent.toml")
        .args(["discovery-history", "--json"]);
    for run in 1..=count {
        cmd.arg("--scan-dir").arg(run.to_string());
    }
    cmd.output().unwrap()
}

fn report(dir: &TempDir, count: usize) -> Value {
    let output = history(dir, count);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["run_count"], count);
    for key in [
        "network_contact",
        "vault_mutated",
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

fn reject(dir: &TempDir, count: usize) {
    let output = history(dir, count);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(
        error["error"]["code"], "invalid_discovery_snapshot",
        "{error}"
    );
}

#[test]
fn tracking_keeps_scan_windows_distinct_and_counts_only_trailing_gaps() {
    let dir = TempDir::new().unwrap();
    let first = scan(
        1,
        "modified",
        vec![candidate("zulu", Some('a')), candidate("alpha", None)],
    );
    save(&dir, 1, &first);
    for run in 1..=6 {
        save(
            &dir,
            run,
            &scan(run, "created", vec![candidate("zulu", Some('a'))]),
        );
    }
    let mut returned = candidate("zulu", Some('b'));
    returned["gated"] = true.into();
    returned["private"] = true.into();
    for run in 2..=6 {
        let rows = if run == 3 {
            vec![returned.clone()]
        } else {
            vec![]
        };
        let mut current = scan(run, "modified", rows);
        if run == 2 {
            current["partial"] = true.into();
        }
        if run == 5 {
            current["interrupted_reason"] = "offline".into();
        }
        save(&dir, run, &current);
    }

    let result = report(&dir, 6);
    assert_eq!(result["partial_scans"], 2);
    let scans = result["scans"].as_array().unwrap();
    assert_eq!(scans.len(), 12);
    assert_eq!(scans[0]["file_name"], "org-created.json");
    assert_eq!(scans[7]["file_name"], "org-modified.json");
    assert_eq!(scans[7]["run"], 2);
    assert_eq!(scans[7]["partial"], true);
    assert_eq!(scans[7]["retrieved_at_utc"], "2020-01-01T12:00:02Z");
    let timelines = result["timelines"].as_array().unwrap();
    assert_eq!(timelines.len(), 3);
    assert_eq!(timelines[0]["file_name"], "org-created.json");
    assert_eq!(timelines[0]["repo_id"], "org/zulu");
    assert_eq!(timelines[0]["missing_runs"], 0);
    assert_eq!(timelines[0]["returns"], 0);
    assert_eq!(timelines[1]["repo_id"], "org/alpha");
    assert_eq!(timelines[1]["missing_runs"], 5);
    assert_eq!(timelines[1]["missing_complete_runs"], 3);
    let row = &timelines[2];
    assert_eq!(row["file_name"], "org-modified.json");
    assert_eq!(row["repo_id"], "org/zulu");
    assert_eq!(row["first_seen_run"], 1);
    assert_eq!(row["last_seen_run"], 3);
    assert_eq!(row["missing_runs"], 3);
    assert_eq!(row["missing_complete_runs"], 2);
    assert_eq!(row["returns"], 1);
    assert_eq!(row["commit_changes"], 1);
    assert_eq!(row["access_changes"], 1);
    let sightings = row["observations"].as_array().unwrap();
    assert_eq!(sightings.len(), 2);
    assert_eq!(sightings[0]["run"], 1);
    assert_eq!(sightings[1]["run"], 3);
    assert_eq!(sightings[1]["commit"], "b".repeat(40));
    assert_eq!(sightings[1]["gated"], true);
    assert_eq!(sightings[1]["private"], true);

    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 6);
    assert_eq!(fs::read_dir(dir.path().join("1")).unwrap().count(), 2);
    assert_eq!(
        fs::read_to_string(dir.path().join("1/org-modified.json")).unwrap(),
        first.to_string()
    );
}

#[test]
fn unknown_commit_breaks_a_revision_comparison_without_hiding_access_changes() {
    let dir = TempDir::new().unwrap();
    save(&dir, 1, &scan(1, "modified", vec![]));
    for (run, commit) in [(2, Some('a')), (3, None), (4, Some('b'))] {
        let mut row = candidate("late", commit);
        row["gated"] = (run == 3).into();
        save(&dir, run, &scan(run, "modified", vec![row]));
    }
    let result = report(&dir, 4);
    let row = &result["timelines"][0];
    assert_eq!(row["first_seen_run"], 2);
    assert_eq!(row["last_seen_run"], 4);
    assert_eq!(row["returns"], 0);
    assert_eq!(row["commit_changes"], 0);
    assert_eq!(row["access_changes"], 2);
    assert_eq!(row["observations"][1].get("commit"), Some(&Value::Null));
}

#[test]
fn mismatched_files_queries_clocks_and_incomplete_runs_fail_without_a_report() {
    let dir = TempDir::new().unwrap();
    save(&dir, 1, &scan(1, "created", vec![]));
    for (path, value) in [
        ("/query/limit", json!(9)),
        ("/pages_fetched", json!(0)),
        ("/pages_fetched", json!(3)),
        ("/candidates/0/repo_id", json!("other/model")),
        ("/query/max_pages", json!(3)),
        ("/publisher_host", json!("example.invalid")),
        ("/retrieved_at_utc", json!("2020-01-01T12:00:01Z")),
        ("/retrieved_at_utc", json!("2020-01-01T12:00:00Z")),
        ("/candidates/0/commit", json!("bad")),
    ] {
        let mut changed = scan(2, "created", vec![candidate("new", Some('b'))]);
        *changed.pointer_mut(path).unwrap() = value;
        save(&dir, 2, &changed);
        reject(&dir, 2);
    }
    save(&dir, 2, &scan(2, "created", vec![]));
    save(&dir, 2, &scan(2, "modified", vec![]));
    reject(&dir, 2);
    save(&dir, 1, &scan(1, "modified", vec![]));
    report(&dir, 2);
    fs::write(dir.path().join("2/.incomplete"), b"").unwrap();
    reject(&dir, 2);
}

#[test]
fn directory_count_has_both_bounds() {
    let dir = TempDir::new().unwrap();
    for run in 1..=33 {
        save(&dir, run, &scan(run, "modified", vec![]));
    }
    report(&dir, 32);
    for count in [1, 33] {
        let output = history(&dir, count);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn differently_cased_repository_names_stay_distinct() {
    let dir = TempDir::new().unwrap();
    save(
        &dir,
        1,
        &scan(1, "created", vec![candidate("Name", Some('a'))]),
    );
    save(
        &dir,
        2,
        &scan(2, "created", vec![candidate("name", Some('b'))]),
    );
    let result = report(&dir, 2);
    let rows = result["timelines"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["repo_id"], "org/Name");
    assert_eq!(rows[0]["missing_runs"], 1);
    assert_eq!(rows[1]["repo_id"], "org/name");
    assert_eq!(rows[1]["first_seen_run"], 2);
    assert_eq!(rows[1]["commit_changes"], 0);
}

#[test]
fn history_caps_observations_across_all_files_and_runs() {
    let dir = TempDir::new().unwrap();
    let rows: Vec<_> = (0..500)
        .map(|i| candidate(&format!("m{i}"), None))
        .collect();
    for run in 1..=3 {
        let folder = dir.path().join(run.to_string());
        fs::create_dir_all(&folder).unwrap();
        let mut snapshot = scan(
            run,
            "modified",
            if run <= 2 { rows.clone() } else { vec![] },
        );
        snapshot["query"]["limit"] = json!(100);
        snapshot["query"]["max_pages"] = json!(5);
        snapshot["pages_fetched"] = json!(5);
        for id in 0..64 {
            if run == 3 && id == 63 {
                snapshot["candidates"] = json!([candidate("extra", None)]);
            }
            let body = snapshot.to_string().replace("org", &format!("org{id}"));
            fs::write(folder.join(format!("org{id}-modified.json")), body).unwrap();
        }
    }
    assert_eq!(report(&dir, 2)["observed_rows"], 64_000);
    reject(&dir, 3);
}

#[test]
fn empty_interruption_reason_never_counts_as_a_complete_gap() {
    let dir = TempDir::new().unwrap();
    save(&dir, 1, &scan(1, "created", vec![candidate("seen", None)]));
    let mut later = scan(2, "created", vec![]);
    later["interrupted_reason"] = json!("");
    save(&dir, 2, &later);
    let result = report(&dir, 2);
    assert_eq!(result["partial_scans"], 1);
    assert_eq!(result["timelines"][0]["missing_complete_runs"], 0);
    later["candidates"] =
        Value::Array((0..11).map(|i| candidate(&format!("m{i}"), None)).collect());
    save(&dir, 2, &later);
    reject(&dir, 2);
}
