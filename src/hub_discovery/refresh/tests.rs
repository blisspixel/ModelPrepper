use super::*;
use crate::fixture::{Server, response};
use serde_json::{Value, json};
use std::path::PathBuf;
use tempfile::TempDir;

fn setup(scopes: &[(&str, &str, u32)]) -> (TempDir, PathBuf, PathBuf) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let input = root.join("baseline");
    fs::create_dir(&input).unwrap();
    for (author, sort, pages) in scopes {
        let old = json!({
            "schema_version":2,"publisher_host":"huggingface.co","network_route":"forged-route",
            "sort":sort,"retrieved_at_utc":"2020-01-01T00:00:00Z",
            "query":{"author":author,"limit":1,"max_pages":pages},"pages_fetched":1,
            "partial":false,"truncated_at_page_limit":false,
            "candidates":[{"repo_id":format!("{author}/one"),"commit":"a".repeat(40),"position":0,"gated":false,"private":false}],
            "network_contact":false,"transfer_authorized":true,"ranked":true,"license_verified":true,
            "absence_implies_removal":true,"guidance":"forged"
        });
        fs::write(input.join(format!("{author}-{sort}.json")), old.to_string()).unwrap();
    }
    (temp, input, root.join("new"))
}

fn run(plan: Plan, out: &Path, responses: Vec<Vec<u8>>) -> (Report, Vec<String>) {
    let server = Server::new(responses);
    let http = Http::fixture(&server.origin);
    let origin = Url::parse(&server.origin).unwrap();
    let report = plan.execute(out, &http, &origin, "direct").unwrap();
    (report, server.finish())
}

fn page(repo: &str, links: &str) -> Vec<u8> {
    response(
        200,
        links,
        json!([{"id":repo,"sha":"b".repeat(40),"gated":false,"private":false}])
            .to_string()
            .as_bytes(),
    )
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

const NEXT: &str = "Link: </api/models?cursor=secret-cursor>; rel=\"next\"\r\n";

#[test]
fn frozen_queries_keep_caps_and_save_replayable_scans() {
    let (_dir, input, out) = setup(&[("org", "created", 1), ("org", "modified", 2)]);
    let plan = prepare(&input, Some(&out)).unwrap();
    let original = input.join("org-created.json");
    let before = fs::read(&original).unwrap();
    let (report, requests) = run(
        plan,
        &out,
        vec![
            page("org/one", NEXT),
            page("org/one", NEXT),
            page("org/two", ""),
        ],
    );
    assert_eq!(requests.len(), 3);
    assert!(requests[0].contains("author=org&limit=1&sort=createdAt"));
    assert!(requests[1].contains("sort=lastModified"));
    assert!(requests[2].contains("cursor=secret-cursor"));
    assert!(report.ok);
    assert_eq!(report.scans[0].status, "partial");
    assert_eq!(report.scans[1].status, "complete");
    assert_eq!(report.observed_rows, 3);
    assert_eq!(report.partial_scans, 1);
    assert_eq!(report.scans[1].result.as_ref().unwrap().pages_fetched, 2);
    assert!(render(&report).contains("2 changes"));
    assert_eq!(fs::read(&original).unwrap(), before);
    let saved = read(&out.join("refresh.json"));
    assert_eq!(saved, serde_json::to_value(&report).unwrap());
    assert_eq!(saved["network_contact"], true);
    assert_eq!(saved["transfer_authorized"], false);
    assert_eq!(saved["monitor_enabled"], false);
    assert!(!out.join("monitor.json").exists());
    let diff = read(&out.join("changes/org-modified.json"));
    assert_eq!(diff["changes"][0]["revision"], "commit_changed");
    assert_eq!(diff["changes"][1]["revision"], "newly_observed");
    let current = read(&out.join("scans/org-modified.json"));
    assert_eq!(current["network_route"], "direct");
    assert!(!current.to_string().contains("secret-cursor"));
    let next = prepare(&out.join("scans"), None).unwrap().preview();
    assert!(render(&next).contains("previous scan partial"));
    assert!(prepare(&input, Some(&out)).is_err());
}

#[test]
fn later_rate_limit_stops_remaining_scopes_and_marks_directory_incomplete() {
    let (_dir, input, out) = setup(&[
        ("aaa", "created", 1),
        ("bbb", "modified", 2),
        ("ccc", "created", 1),
    ]);
    let plan = prepare(&input, None).unwrap();
    let (report, requests) = run(
        plan,
        &out,
        vec![
            page("aaa/one", ""),
            page("bbb/one", NEXT),
            response(
                429,
                "Content-Encoding: gzip\r\nRetry-After: 9000\r\n",
                b"private body",
            ),
        ],
    );
    assert_eq!(requests.len(), 3);
    assert!(!report.ok);
    assert_eq!(report.scans[1].error_code, Some("source_rate_limited"));
    assert_eq!(report.scans[1].retry_after_seconds, Some(3600));
    assert_eq!(report.scans[2].status, "skipped");
    assert!(render(&report).contains("retry after 3600s"));
    let saved = read(&out.join("refresh.json")).to_string();
    assert!(!saved.contains("secret-cursor"));
    assert!(!saved.contains("private body"));
    assert!(out.join("scans/aaa-created.json").exists());
    assert!(!out.join("scans/bbb-modified.json").exists());
    assert!(out.join("scans/.incomplete").exists());
    assert!(prepare(&out.join("scans"), None).is_err());
    assert!(prepare(&input, None).is_ok());
}

#[test]
fn bad_pages_never_publish_a_partial_baseline() {
    for responses in [
        vec![response(403,"",b"")],
        vec![page("org/one",NEXT),response(200,"",b"not JSON")],
        vec![page("org/one","Link: <https://other.example/api/models>; rel=\"next\"\r\n")],
        vec![response(200,"",br#"[{"id":"org/a","gated":false,"private":false},{"id":"org/b","gated":false,"private":false}]"#)]
    ]{
        let (_dir,input,out)=setup(&[("org","modified",2)]);
        let plan=prepare(&input,None).unwrap();
        let (report,_)=run(plan,&out,responses);
        assert!(!report.ok);
        assert!(report.scans[0].error_code.is_some());
        assert!(out.join("scans/.incomplete").is_file());
        assert!(input.join("org-modified.json").exists());
    }
}

#[test]
fn monitor_uses_frozen_inputs_and_matches_offline_replay() {
    let (_dir, input, out) = setup(&[("org", "created", 1), ("org", "modified", 1)]);
    let plan = prepare(&input, Some(&out))
        .unwrap()
        .with_monitor(true)
        .unwrap();
    // A second read of the original baseline would fail here.
    let archived = input.with_file_name("archived");
    fs::rename(&input, &archived).unwrap();
    let (report, requests) = run(plan, &out, vec![page("org/one", NEXT), page("org/new", "")]);
    assert_eq!(requests.len(), 2);
    assert!(report.ok);
    assert_eq!(report.monitor_event_count, Some(2));
    assert!(render(&report).contains("2 events in monitor.json"));
    let summary = read(&out.join("refresh.json"));
    assert_eq!(summary["monitor_enabled"], true);
    assert_eq!(summary["monitor_event_count"], 2);
    assert_eq!(summary["network_contact"], true);
    let monitor = read(&out.join("monitor.json"));
    assert_eq!(monitor["latest_partial_scans"], 1);
    assert_eq!(monitor["network_contact"], false);
    assert_eq!(monitor["events"][0]["reasons"], json!(["first_seen"]));
    assert_eq!(monitor["events"][1]["reasons"], json!(["commit_changed"]));
    assert!(!monitor.to_string().contains("secret-cursor"));
    let offline = history::monitor::build(&[archived, out.join("scans")]).unwrap();
    assert_eq!(monitor, serde_json::to_value(offline).unwrap());
}

#[test]
fn failed_monitored_refresh_keeps_marker_without_publishing_events() {
    let (_dir, input, out) = setup(&[("aaa", "created", 1), ("bbb", "modified", 1)]);
    let plan = prepare(&input, None).unwrap().with_monitor(true).unwrap();
    let (report, requests) = run(
        plan,
        &out,
        vec![page("aaa/new", ""), response(403, "", b"")],
    );
    assert_eq!(requests.len(), 2);
    assert!(!report.ok);
    assert!(report.monitor_event_count.is_none());
    assert!(render(&report).contains("incomplete refresh"));
    assert!(out.join("scans/.incomplete").exists());
    assert!(!out.join("monitor.json").exists());
    assert_eq!(
        read(&out.join("refresh.json"))["monitor_event_count"],
        Value::Null
    );
}

#[test]
fn unchanged_run_has_zero_events_and_equal_timestamps_are_ambiguous() {
    let (_dir, input, out) = setup(&[("org", "modified", 1)]);
    let plan = prepare(&input, None).unwrap().with_monitor(true).unwrap();
    let scan = &plan.previous[0];
    let mut history = history::Report::new(2);
    assert_eq!(
        history
            .add_series(
                "org-modified.json",
                [Ok(scan.clone()), Ok(scan.clone())].into_iter()
            )
            .unwrap_err()
            .code,
        "invalid_discovery_snapshot"
    );

    let same = json!([{"id":"org/one","sha":"a".repeat(40),"gated":false,"private":false}]);
    let (report, requests) = run(
        plan,
        &out,
        vec![response(200, "", same.to_string().as_bytes())],
    );
    assert_eq!(requests.len(), 1);
    assert!(report.ok);
    assert_eq!(report.monitor_event_count, Some(0));
    assert_eq!(read(&out.join("monitor.json"))["events"], json!([]));
    assert!(!out.join("scans/.incomplete").exists());
}

#[test]
fn invalid_monitor_input_fails_preflight_and_off_author_response_cannot_finish() {
    let (_dir, input, out) = setup(&[("org", "created", 1)]);
    let mut plan = prepare(&input, None).unwrap();
    plan.previous[0].pages_fetched = 0;
    assert!(plan.with_monitor(true).is_err());
    assert!(!out.exists());

    let plan = prepare(&input, None).unwrap().with_monitor(true).unwrap();
    let server = Server::new(vec![page("other/one", "")]);
    let http = Http::fixture(&server.origin);
    let origin = Url::parse(&server.origin).unwrap();
    let err = plan.execute(&out, &http, &origin, "direct").err().unwrap();
    assert_eq!(err.code, "invalid_discovery_snapshot");
    assert_eq!(server.finish().len(), 1);
    assert!(out.join("scans/.incomplete").exists());
    assert!(!out.join("monitor.json").exists());
    assert!(prepare(&out.join("scans"), None).is_err());
}

#[test]
fn monitored_restriction_uses_the_observation_already_fetched() {
    let (_dir, input, out) = setup(&[("org", "created", 1)]);
    let plan = prepare(&input, None).unwrap().with_monitor(true).unwrap();
    let page = response(
        200,
        "",
        br#"[{"id":"org/one","private":false,"gated":"manual"}]"#,
    );
    let (report, requests) = run(plan, &out, vec![page]);
    assert_eq!(requests.len(), 1);
    assert_eq!(report.monitor_restriction_count, Some(1));
    assert_eq!(
        read(&out.join("refresh.json"))["monitor_restriction_count"],
        1
    );
    let monitor = read(&out.join("monitor.json"));
    assert_eq!(monitor["events"][0]["restrictions_added"], json!(["gated"]));
    assert_eq!(monitor["recorded_event_count"], Value::Null);
}

#[test]
fn checked_empty_files_describe_new_responses_only() {
    let (_dir, input, out) = setup(&[("org", "created", 1), ("org", "modified", 1)]);
    let path = input.join("org-created.json");
    let mut empty = read(&path);
    empty["candidates"] = json!([]);
    fs::write(path, empty.to_string()).unwrap();
    let plan = prepare(&input, Some(&out))
        .unwrap()
        .with_monitor(true)
        .unwrap();
    let (report, _) = run(
        plan,
        &out,
        vec![page("org/one", ""), response(200, "", b"[]")],
    );
    assert!(report.ok);
    assert_eq!(report.empty_files, ["org-modified.json"]);
    assert_eq!(
        read(&out.join("monitor.json"))["latest_empty_files"],
        json!(report.empty_files)
    );
}
