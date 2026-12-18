use super::*;
use crate::fixture::{Server, response};
use serde_json::{Value, json};
use std::fs;

fn target() -> Target {
    Target::new(
        "demo/model",
        "a".repeat(40),
        "nested/tiny model.gguf".into(),
    )
    .unwrap()
}

fn linked() -> String {
    format!(
        "Location: https://cdn-lfs.hf.co/hidden?signature=private\r\nX-Repo-Commit: {}\r\nX-Linked-Size: 1234\r\nX-Linked-Etag: \"{}\"\r\n",
        "a".repeat(40),
        "b".repeat(64)
    )
}

fn probe(status: u16, headers: &str, older: Option<&Path>, feeds: &[PathBuf]) -> Report {
    let server = Server::new(vec![response(status, headers, b"")]);
    let report = target()
        .run(feeds, older, None, Some(&Http::fixture(&server.origin)))
        .unwrap();
    let requests = server.finish();
    assert!(requests[0].starts_with(&format!(
        "HEAD /demo/model/resolve/{}/nested/tiny%20model.gguf HTTP/",
        "a".repeat(40)
    )));
    assert!(!requests[0].to_ascii_lowercase().contains("authorization:"));
    assert!(!report.transfer_authorized && !report.vault_mutated);
    assert!(!serde_json::to_string(&report).unwrap().contains("private"));
    report
}

fn save(report: &Report, path: &Path, time: i64) {
    let mut json = serde_json::to_value(report).unwrap();
    json["observation"]["observed_unix"] = json!(time);
    json["observation"]["observed_utc"] = json!(crate::hub_discovery::utc_timestamp(time));
    fs::write(path, json.to_string()).unwrap();
}

#[test]
fn only_a_dated_change_in_access_to_the_same_weight_prompts_review() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("before.json");
    let new = dir.path().join("after.json");
    let feed = dir.path().join("feed.json");
    let first = probe(302, &linked(), None, &[]);
    assert_eq!(first.change, "first_observation");
    assert!(!first.review_preservation);
    save(&first, &old, 100);
    let timestamp = crate::hub_discovery::utc_timestamp(now());
    let today = &timestamp[..10];
    for (title, date, service, stale) in [
        (
            "demo/model hosted API deprecated, weights remain public",
            today,
            1,
            0,
        ),
        ("Mirror repost: demo/model removed", "2000-01-01", 0, 1),
        ("demo/model weights are gated", today, 0, 0),
    ] {
        fs::write(&feed,json!({"version":"https://jsonfeed.org/version/1.1","title":"fixture","items":[{"title":title,"url":"https://untrusted.invalid/redirect","date_published":date}]}).to_string()).unwrap();
        let unchanged = probe(302, &linked(), Some(&old), std::slice::from_ref(&feed));
        let context = unchanged.context.unwrap();
        assert_eq!(
            (
                context.matching_stories,
                context.service_notices,
                context.stale
            ),
            (1, service, stale)
        );
        assert!(!unchanged.review_preservation);
        assert_eq!(unchanged.change, "unchanged");
    }
    let gated = probe(403, "X-Error-Code: GatedRepo\r\n", Some(&old), &[feed]);
    assert!(gated.review_preservation && gated.complete());
    assert!(gated.render().contains("Review preservation"));
    assert!(gated.render().contains("1970-01-01T00:01:40Z"));
    save(&gated, &new, 200);
    let replay = target().run(&[], Some(&old), Some(&new), None).unwrap();
    assert_eq!(replay.change, "access_changed");
    assert!(!replay.review_preservation && !replay.network_contact);
    assert!(replay.render().contains("Offline replay"));
    assert!(!probe(403, "X-Error-Code: GatedRepo\r\n", Some(&new), &[]).review_preservation);
    assert_eq!(
        probe(302, &linked(), Some(&new), &[]).change,
        "link_returned"
    );
    for reason in ["RevisionNotFound", "EntryNotFound"] {
        assert!(
            probe(404, &format!("X-Error-Code: {reason}\r\n"), Some(&old), &[]).review_preservation
        );
    }
}

#[test]
fn ambiguous_http_and_changed_identity_never_imply_loss() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("before");
    save(&probe(307, &linked(), None, &[]), &old, 100);
    for (status, headers) in [
        (200, String::new()),
        (429, "X-Error-Code: GatedRepo\r\n".into()),
        (503, String::new()),
        (404, "X-Error-Code: RepoNotFound\r\n".into()),
        (401, String::new()),
        (403, String::new()),
        (
            403,
            "X-Error-Code: GatedRepo\r\nX-Error-Code: GatedRepo\r\n".into(),
        ),
        (302, linked().replace("cdn-lfs.hf.co", "evil.example")),
        (302, linked().replace("1234", "0")),
        (302, linked().replace(&"a".repeat(40), "main")),
        (302, format!("{}X-Linked-Size: 1234\r\n", linked())),
    ] {
        let report = probe(status, &headers, Some(&old), &[]);
        assert_eq!(report.change, "inconclusive");
        assert!(!report.review_preservation && !report.complete());
        assert!(report.render().contains("Retry later"));
    }
    let conflict = probe(302, &linked().replace("1234", "1235"), Some(&old), &[]);
    assert_eq!(conflict.change, "identity_conflict");
    assert!(!conflict.review_preservation && !conflict.complete());
}

#[test]
fn replay_checks_identity_order_clock_and_source_before_contact() {
    assert!(Target::new("demo/model", "main".into(), "a.gguf".into()).is_err());
    for path in ["../x.gguf", "x.txt", "x.gguf?url=other", "/a.gguf"] {
        assert!(Target::new("demo/model", "a".repeat(40), path.into()).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("saved");
    let report = probe(302, &linked(), None, &[]);
    save(&report, &old, 100);
    assert!(target().run(&[], Some(&old), Some(&old), None).is_err());
    let original: Value = serde_json::from_slice(&fs::read(&old).unwrap()).unwrap();
    for (pointer, invalid) in [
        ("/schema_version", json!(2)),
        ("/target/repo", json!("other/model")),
        ("/target/revision", json!("c".repeat(40))),
        ("/target/file", json!("other.gguf")),
        ("/source_url", json!("https://elsewhere.invalid")),
        ("/mode", json!("replay")),
        ("/observation/http_status", json!(403)),
        ("/observation/observed_utc", json!("yesterday")),
        ("/observation/access/sha256", json!("not a digest")),
    ] {
        let mut modified = original.clone();
        *modified.pointer_mut(pointer).unwrap() = invalid;
        fs::write(&old, modified.to_string()).unwrap();
        assert!(
            target()
                .run(&[], Some(&old), None, Some(&Http::default()))
                .is_err()
        );
    }
    save(&report, &old, now() + 3600);
    assert!(target().load(&old).is_err());
    let preview = target()
        .run(&[dir.path().join("absent")], None, None, None)
        .unwrap();
    assert!(!preview.network_contact && !preview.complete());
    assert!(preview.render().contains("Use --check"));
}

#[test]
fn ambiguous_redirects_and_corrupt_saved_sizes_fail_closed() {
    for headers in [
        linked().replace("X-Linked-Etag:", "Other:"),
        linked().replace(&"b".repeat(64), "not-a-sha256"),
        format!(
            "{}X-Error-Code: first\r\nX-Error-Code: second\r\n",
            linked()
        ),
        format!("{}Location: https://hf.co/other\r\n", linked()),
        linked().replace("1234", "18446744073709551616"),
    ] {
        let r = probe(302, &headers, None, &[]);
        assert!(!r.complete());
        assert_eq!(r.change, "inconclusive");
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("observation");
    let linked = probe(302, &linked(), None, &[]);
    save(&linked, &p, 100);
    let mut json: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
    json["observation"]["access"]["size_bytes"] = json!(0);
    fs::write(&p, json.to_string()).unwrap();
    assert!(target().load(&p).is_err());
}
