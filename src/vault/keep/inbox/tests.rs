use super::*;
use serde_json::json;

fn preferences() -> Preferences {
    Preferences::parse(
        r#"
        schema_version = 1
        max_models = 2
        max_model_bytes = 1024
        max_run_bytes = 2048
        [[publishers]]
        author = "Org"
        prefix = "model-"
        tasks = ["text-generation"]
        limit = 5
        "#,
    )
    .unwrap()
}

fn pin(name: &str, revision: u64) -> Lead {
    Lead {
        repo: format!("Org/model-{name}"),
        revision: format!("{revision:040x}"),
        task: Some("text-generation".into()),
    }
}

fn saved(prefs: &Preferences, pins: Vec<Lead>) -> Queue {
    let mut queue = Queue::load(None, prefs).unwrap();
    queue
        .merge(prefs, pins, &Observations::default(), 10)
        .unwrap();
    Queue::load(Some(queue.encode().unwrap()), prefs).unwrap()
}

#[test]
fn rotating_windows_keep_old_pins_and_apply_current_exclusions_to_both_windows() {
    let mut prefs = preferences();
    let mut q = saved(&prefs, vec![pin("old", 1), pin("a", 1), pin("drop", 1)]);
    prefs.exclude.push("ORG/MODEL-DROP".into());
    let changes = q
        .merge(
            &prefs,
            vec![pin("A", 1), pin("a", 2), pin("drop", 2)],
            &Observations::default(),
            20,
        )
        .unwrap();
    assert_eq!((changes.added, changes.removed, changes.queued), (1, 1, 3));
    assert!(changes.scan_only);
    let bytes = q.encode().unwrap();
    let mut restored = Queue::load(Some(bytes.clone()), &prefs).unwrap();
    assert_eq!(restored.pins, [pin("old", 1), pin("a", 1), pin("a", 2)]);
    assert_eq!(restored.last_scan_utc_seconds, Some(20));
    let stale = restored.merge(&prefs, vec![pin("late", 1)], &Observations::default(), 19);
    assert_eq!(stale.err().unwrap().code, "invalid_clock");
    assert_eq!(restored.encode().unwrap(), bytes);
}

fn result(name: &str, outcome: &'static str) -> Entry {
    let lead = pin(name, 1);
    let mut entry = Entry::new(lead.repo.to_ascii_lowercase());
    entry.revision = Some(lead.revision);
    entry.outcome = outcome;
    entry
}

#[test]
fn acknowledgement_removes_only_exact_finished_pins_and_rotates_failures() {
    let prefs = preferences();
    let mut q = saved(
        &prefs,
        ["a", "b", "c", "d", "e", "f", "g", "h", "i"]
            .map(|name| pin(name, 1))
            .into(),
    );
    // A scan published another revision while an earlier transfer was running.
    q.merge(&prefs, vec![pin("a", 2)], &Observations::default(), 11)
        .unwrap();
    let mut unpinned = result("i", "sealed");
    unpinned.revision = None;
    let changes = q.acknowledge(&[
        result("a", "sealed"),
        result("b", "revision_recorded"),
        result("c", "declined"),
        result("d", "excluded"),
        result("e", "failed"),
        result("f", "paused"),
        result("g", "deferred_slice"),
        unpinned,
    ]);
    assert!(!changes.scan_only);
    assert_eq!((changes.removed, changes.queued), (4, 6));
    assert_eq!(
        q.pins,
        [
            pin("f", 1),
            pin("g", 1),
            pin("h", 1),
            pin("i", 1),
            pin("a", 2),
            pin("e", 1)
        ]
    );
    assert_eq!(q.acknowledge(&[result("a", "sealed")]).removed, 0);
}

#[test]
fn rejects_corruption_changed_rules_and_out_of_scope_or_duplicate_pins() {
    let mut prefs = preferences();
    let queue = saved(&prefs, vec![pin("a", 1)]);
    let original = serde_json::to_value(&queue).unwrap();
    assert!(Queue::load(Some(b"{".to_vec()), &prefs).is_err());
    for (pointer, value) in [
        ("/schema_version", json!(2)),
        ("/last_scan_utc_seconds", json!(null)),
        ("/pins/0/repo", json!("Other/model-a")),
        ("/pins/0/repo", json!("Org/unmatched")),
        ("/pins/0/repo", json!("Org/model-../bad")),
        ("/pins/0/task", json!("image-classification")),
        ("/pins/0/task", json!(null)),
        ("/pins/0/revision", json!("main")),
        ("/pins/0/revision", json!("A".repeat(40))),
        ("/pins", json!([pin("a", 1), pin("A", 1)])),
    ] {
        let mut invalid = original.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(
            Queue::load(Some(serde_json::to_vec(&invalid).unwrap()), &prefs).is_err(),
            "{pointer}"
        );
    }
    let mut unknown = original;
    unknown["pins"][0]["approved"] = json!(true);
    assert!(Queue::load(Some(serde_json::to_vec(&unknown).unwrap()), &prefs).is_err());
    prefs.publishers[0].prefix = "model-a".into();
    assert!(Queue::load(Some(queue.encode().unwrap()), &prefs).is_err());
}

#[test]
fn capacity_is_inclusive_and_overflow_never_silently_evicts_a_pin() {
    let prefs = preferences();
    let mut q = saved(&prefs, (0..MAX_PINS as u64).map(|i| pin("a", i)).collect());
    assert_eq!(q.pins.len(), MAX_PINS);
    q.pins.push(pin("b", 1));
    assert!(q.encode().is_err());
    assert!(Queue::load(Some(serde_json::to_vec(&q).unwrap()), &prefs).is_err());
}
