//! Exercise the offline locator with synthetic inventories and saved resolve reports.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

fn weight(path: &str, digit: &str, size: u64) -> Value {
    json!({"path":path, "role":"weight", "size_bytes":size, "required":true,
        "upstream_hash":{"algorithm":"sha256","value":digit.repeat(64)}})
}

fn inventory(repo: &str, files: Vec<Value>) -> Value {
    let mut input: Value = serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    input["source"]["repo_id"] = repo.into();
    input["files"] = files.into();
    input["license"]["paths"] = json!([]);
    input
}

fn invoke(reference: &Value, candidates: &[Value], args: &[&str]) -> Output {
    let root = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(root.path())
        .arg("locate-weights")
        .env("MODELPREPPER_TEXT", "1");
    cmd.args(args);
    let inputs = std::iter::once(reference).chain(candidates);
    for (i, input) in inputs.clone().enumerate() {
        let name = format!("{i}.json");
        fs::write(root.path().join(&name), input.to_string()).unwrap();
        cmd.arg(if i == 0 { "--reference" } else { "--candidate" })
            .arg(name);
    }
    let output = cmd.output().unwrap();
    assert_eq!(
        fs::read_dir(root.path()).unwrap().count(),
        candidates.len() + 1
    );
    for (i, input) in inputs.enumerate() {
        let file = root.path().join(format!("{i}.json"));
        assert_eq!(fs::read_to_string(file).unwrap(), input.to_string());
    }
    output
}

fn locate(reference: &Value, candidates: &[Value]) -> Value {
    let report = read_report(invoke(reference, candidates, &["--json"]));
    assert_eq!(report["role"], "weight");
    report
}

fn read_report(output: Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    for key in [
        "network_contact",
        "vault_mutated",
        "license_verified",
        "transfer_authorized",
    ] {
        assert_eq!(report[key], false, "{key}");
    }
    assert_eq!(report.get("workspace_bytes"), Some(&Value::Null));
    report
}

fn rejected(reference: &Value, candidates: &[Value], code: &str) {
    let output = invoke(reference, candidates, &["--json"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

#[test]
fn distinct_digests_count_once_across_renames_copies_and_revisions() {
    let mut reference = inventory(
        "example/original",
        vec![
            weight("second.bin", "b", 7),
            weight("first.bin", "a", 10),
            weight("copy.bin", "a", 10),
        ],
    );
    let mut first = inventory(
        "example/mirror",
        vec![weight("z.bin", "a", 10), weight("a.bin", "a", 10)],
    );
    first["source"]["gated"] = true.into();
    let mut later = inventory("example/mirror", vec![weight("renamed.bin", "b", 7)]);
    later["source"]["resolved_revision"] = "f".repeat(40).into();
    let other = json!({
        "schema_version":1, "mode":"resolved_inventory", "transfer_authorized":false,
        "inventory":inventory("example/other", vec![weight("another.bin","a",10)]),
        "evidence":[{"path":"LICENSE","sha256":"9".repeat(64),"text":"private test evidence"}]
    });
    let mut candidates = [other, later, first];
    let report = locate(&reference, &candidates);
    assert!(!report.to_string().contains("private test evidence"));
    assert_eq!(report["reference"]["weight_paths"], 3);
    assert_eq!(report["candidates"][0]["gated"], true);
    assert_eq!(report["candidates"][1]["resolved_revision"], "f".repeat(40));
    assert_eq!(report["candidates"][2]["repo_id"], "example/other");
    assert_eq!(report["matched_weights"], 2);
    assert_eq!(report["unmatched_weights"], 0);
    assert_eq!(report["matched_bytes"], 17);
    assert_eq!(
        report["weights"],
        json!([
            {"sha256":"a".repeat(64),"size_bytes":10,"reference_paths":["copy.bin","first.bin"],
                "locations":[{"candidate_index":0,"paths":["a.bin","z.bin"]},
                             {"candidate_index":2,"paths":["another.bin"]}]},
            {"sha256":"b".repeat(64),"size_bytes":7,"reference_paths":["second.bin"],
                "locations":[{"candidate_index":1,"paths":["renamed.bin"]}]}
        ])
    );
    candidates.reverse();
    candidates[0]["files"].as_array_mut().unwrap().reverse();
    reference["files"].as_array_mut().unwrap().reverse();
    assert_eq!(locate(&reference, &candidates), report);
    let output = invoke(&reference, &candidates, &[]);
    assert!(output.status.success(), "{output:?}");
    let body = String::from_utf8(output.stdout).unwrap();
    assert!(!body.contains("private test evidence"));
    for expected in [
        "example/original",
        "example/mirror",
        "renamed.bin",
        "second.bin",
    ] {
        assert!(body.contains(expected), "{body}");
    }
}

#[test]
fn unknown_identity_is_distinct_from_unmatched_and_non_weight() {
    let mut missing = weight("missing.bin", "a", 5);
    missing["upstream_hash"] = Value::Null;
    let mut legacy = weight("legacy.bin", "b", 6);
    legacy["upstream_hash"] = json!({"algorithm":"git_sha1","value":"b".repeat(40)});
    let mut projector = weight("mmproj.gguf", "c", 7);
    projector["role"] = "projector".into();
    let reference = inventory(
        "example/old",
        vec![
            missing,
            legacy.clone(),
            weight("same.bin", "c", 7),
            projector.clone(),
        ],
    );
    let candidate = inventory(
        "example/new",
        vec![
            legacy,
            projector,
            weight("same.bin", "d", 7),
            weight("missing.bin", "a", 5),
        ],
    );
    let report = locate(&reference, &[candidate]);
    assert_eq!(report["matched_weights"], 0);
    assert_eq!(report["unmatched_weights"], 1);
    assert_eq!(report["matched_bytes"], 0);
    assert_eq!(
        report["unmatched_paths_without_sha256"],
        json!(["legacy.bin", "missing.bin"])
    );
    assert_eq!(
        report["weights"],
        json!([
            {"sha256":"c".repeat(64),"size_bytes":7,"reference_paths":["same.bin"],"locations":[]}
        ])
    );
}

#[test]
fn reject_self_matches_duplicate_pins_incomplete_inputs_and_conflicting_sizes() {
    let reference = inventory("example/source", vec![weight("a.bin", "a", 5)]);
    let candidate = inventory("example/copy", vec![weight("b.bin", "a", 5)]);
    let mut alias = candidate.clone();
    alias["source"]["repo_id"] = "https://huggingface.co/example/copy/".into();
    rejected(
        &reference,
        std::slice::from_ref(&reference),
        "invalid_inventory",
    );
    rejected(&reference, &[candidate.clone(), alias], "invalid_inventory");
    let mut incomplete = candidate.clone();
    incomplete["complete"] = false.into();
    rejected(
        &reference,
        &[candidate.clone(), incomplete],
        "incomplete_inventory",
    );
    let conflict = inventory("example/conflict", vec![weight("c.bin", "a", 6)]);
    rejected(&reference, &[candidate, conflict], "invalid_inventory");
}

#[test]
fn projector_search_excludes_identical_weight_bytes_on_both_sides() {
    let mut projector = weight("mmproj.gguf", "a", 5);
    projector["role"] = "projector".into();
    let model = weight("model.gguf", "a", 5);
    let reference = inventory("example/old", vec![model.clone(), projector.clone()]);
    projector["path"] = "gguf/mmproj.gguf".into();
    let candidates = [inventory("example/new", vec![model, projector])];
    let report = read_report(invoke(
        &reference,
        &candidates,
        &["--role", "projector", "--json"],
    ));
    assert_eq!(report["role"], "projector");
    assert_eq!(report["matched_bytes"], 5);
    assert_eq!(
        report["weights"],
        json!([
             {"sha256":"a".repeat(64),"size_bytes":5,"reference_paths":["mmproj.gguf"],
               "locations":[{"candidate_index":0,"paths":["gguf/mmproj.gguf"]}]}
        ])
    );
}

#[test]
fn matched_byte_overflow_across_two_candidates_is_refused() {
    let a = weight("a.bin", "a", u64::MAX);
    let b = weight("b.bin", "b", 1);
    let reference = inventory("example/reference", vec![a.clone(), b.clone()]);
    let candidates = [
        inventory("example/a", vec![a]),
        inventory("example/b", vec![b]),
    ];
    rejected(&reference, &candidates, "invalid_inventory");
}

#[test]
fn candidate_count_is_bounded_even_for_distinct_pins() {
    let reference = inventory("example/source", vec![weight("a.bin", "a", 5)]);
    let candidates: Vec<_> = (0..65)
        .map(|i| inventory(&format!("example/copy-{i}"), vec![weight("b.bin", "a", 5)]))
        .collect();
    let report = locate(&reference, &candidates[..64]);
    assert_eq!(
        report["weights"][0]["locations"].as_array().unwrap().len(),
        64
    );
    assert_eq!(report["matched_bytes"], 5);
    let output = invoke(&reference, &candidates, &["--json"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
}

#[test]
fn text_distinguishes_unmatched_from_unknown_and_shows_the_destination() {
    let mut unknown = weight("unknown.bin", "d", 4);
    unknown["upstream_hash"] = Value::Null;
    let reference = inventory(
        "example/old",
        vec![
            weight("found.bin", "a", 4),
            weight("missing.bin", "b", 4),
            unknown,
        ],
    );
    let candidate = inventory("example/new", vec![weight("new/found.bin", "a", 4)]);
    let output = invoke(&reference, &[candidate], &[]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "[0] example/new@",
        "[0]  new/found.bin",
        "reference  missing.bin",
        "no match in supplied candidates",
        "unknown SHA-256  unknown.bin",
        "Untrusted metadata",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn file_limit_includes_the_reference_and_non_weight_entries() {
    let root = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(root.path())
        .args(["locate-weights", "--json"]);
    let mut input = inventory("example/reference", vec![weight("model.bin", "a", 1)]);
    let files = input["files"].as_array_mut().unwrap();
    for i in 1..10_000 {
        files.push(json!({"path":format!("notes/{i}.txt"),"role":"other",
            "size_bytes":1,"required":false,"upstream_hash":null}));
    }
    for i in 0..5 {
        input["source"]["repo_id"] = format!("example/source-{i}").into();
        let name = format!("{i}.json");
        fs::write(root.path().join(&name), input.to_string()).unwrap();
        cmd.arg(if i == 0 { "--reference" } else { "--candidate" })
            .arg(name);
    }
    let report = read_report(cmd.output().unwrap());
    assert_eq!(report["matched_weights"], 1);
    let extra = inventory("example/extra", vec![weight("extra.bin", "b", 1)]);
    fs::write(root.path().join("extra.json"), extra.to_string()).unwrap();
    let output = cmd.args(["--candidate", "extra.json"]).output().unwrap();
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], "invalid_inventory");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("50000")
    );
}
