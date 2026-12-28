//! Compare synthetic historical pins with possible replacements, entirely offline.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

fn file(path: &str, role: &str, hash: &str) -> Value {
    json!({"path": path, "role": role, "size_bytes": 12, "required": false,
           "upstream_hash": {"algorithm": "sha256", "value": hash.repeat(64)}})
}

fn inventory(repo: &str, files: Vec<Value>) -> Value {
    let mut doc: Value = serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    doc["source"]["repo_id"] = repo.into();
    doc["license"]["paths"] = json!([]);
    doc["files"] = files.into();
    doc
}

fn invoke(references: &[Value], candidates: &[Value], json: bool) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path())
        .env("MODELPREPPER_TEXT", "1")
        .arg("recovery-candidates");
    if json {
        cmd.arg("--json");
    }
    for (flag, sources) in [("--reference", references), ("--candidate", candidates)] {
        for (i, source) in sources.iter().enumerate() {
            let name = format!("source-{flag}-{i}.json");
            fs::write(dir.path().join(&name), source.to_string()).unwrap();
            cmd.arg(flag).arg(name);
        }
    }
    let output = cmd.output().unwrap();
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        references.len() + candidates.len()
    );
    output
}

fn report(references: &[Value], candidates: &[Value]) -> Value {
    let output = invoke(references, candidates, true);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["schema_version"], 1);
    for key in [
        "network_contact",
        "vault_mutated",
        "license_verified",
        "transfer_authorized",
    ] {
        assert_eq!(result[key], false, "{key}");
    }
    assert_eq!(result.get("workspace_bytes"), Some(&Value::Null));
    result
}

fn reject(references: &[Value], candidates: &[Value], code: &str) {
    let output = invoke(references, candidates, true);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let err: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(err["error"]["code"], code, "{err}");
}

#[test]
fn all_reference_paths_are_reported_once_even_with_shared_content_and_aliases() {
    let mut references = [
        inventory(
            "org/two",
            vec![
                file("model.bin", "weight", "a"),
                file("vision.gguf", "projector", "a"),
            ],
        ),
        inventory(
            "org/one",
            vec![file("z.bin", "weight", "a"), file("a.bin", "weight", "a")],
        ),
    ];
    let mut both = inventory(
        "new/both",
        vec![
            file("b.gguf", "weight", "a"),
            file("a.gguf", "weight", "a"),
            file("projector.gguf", "projector", "a"),
        ],
    );
    both["source"]["gated"] = true.into();
    both["license"]["license_id"] = "other".into();
    let mut candidates = [
        inventory("new/model", vec![file("other.bin", "weight", "a")]),
        json!({"schema_version":1,"mode":"resolved_inventory","transfer_authorized":false,
            "inventory":both,"evidence":[{"path":"LICENSE","sha256":"8".repeat(64),"text":"private evidence"}]}),
    ];
    let result = report(&references, &candidates);
    assert!(!result.to_string().contains("private evidence"));
    assert_eq!(result["candidates"][0]["gated"], true);
    assert_eq!(result["candidates"][0]["license_id"], "other");
    let refs = &result["references"];
    assert_eq!(refs[0]["source"]["repo_id"], "org/one");
    assert_eq!(refs[0]["known_identities"], 1);
    assert_eq!(refs[0]["full_candidates"], json!([0, 1]));
    assert_eq!(refs[1]["coverage"], "single_pin");
    assert_eq!(refs[1]["matched_identities"], 2);
    assert_eq!(refs[1]["full_candidates"], json!([0]));
    assert_eq!(
        refs[1]["partial_candidates"],
        json!([{"candidate_index":1,"matched_identities":1}])
    );
    let identities = result["identities"].as_array().unwrap();
    assert_eq!(identities.len(), 2);
    assert_eq!(identities[0]["role"], "weight");
    assert_eq!(
        identities[0]["references"],
        json!([{"index":0,"paths":["a.bin","z.bin"]},{"index":1,"paths":["model.bin"]}])
    );
    assert_eq!(
        identities[0]["candidates"],
        json!([{"index":0,"paths":["a.gguf","b.gguf"]},{"index":1,"paths":["other.bin"]}])
    );
    assert_eq!(identities[1]["role"], "projector");
    assert_eq!(
        identities[1]["candidates"],
        json!([{"index":0,"paths":["projector.gguf"]}])
    );
    candidates.reverse();
    references.reverse();
    references[0]["files"].as_array_mut().unwrap().reverse();
    assert_eq!(result, report(&references, &candidates));
}

#[test]
fn split_sources_gaps_and_unidentified_files_cannot_supply_a_full_match() {
    let model = file("model.bin", "weight", "a");
    let mut missing = file("no-hash.gguf", "projector", "b");
    missing["upstream_hash"] = Value::Null;
    let mut git = file("legacy.bin", "weight", "d");
    git["upstream_hash"] = json!({"algorithm":"git_sha1","value":"d".repeat(40)});
    let references = [
        inventory(
            "org/a",
            vec![model.clone(), file("vision.gguf", "projector", "b")],
        ),
        inventory(
            "org/b",
            vec![model.clone(), file("unmatched.bin", "weight", "b")],
        ),
        inventory("org/c", vec![model.clone(), missing, git]),
        inventory("org/d", vec![file("notes.txt", "other", "a")]),
    ];
    let candidates = [
        inventory("new/model", vec![model]),
        inventory(
            "new/vision",
            vec![file("new/vision.gguf", "projector", "b")],
        ),
    ];
    let result = report(&references, &candidates);
    let rows = result["references"].as_array().unwrap();
    for (row, expected) in rows
        .iter()
        .zip(["split_pins", "missing", "unknown", "no_payload"])
    {
        assert_eq!(row["coverage"], expected);
        assert_eq!(row["full_candidates"], json!([]));
    }
    assert_eq!(rows[0]["matched_identities"], 2);
    assert_eq!(rows[1]["matched_identities"], 1);
    assert_eq!(rows[2]["partial_candidates"][0]["matched_identities"], 1);
    assert_eq!(
        rows[2]["unknown_paths"],
        json!([{"role":"weight","path":"legacy.bin"},{"role":"projector","path":"no-hash.gguf"}])
    );
    let output = invoke(&references, &candidates, false);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "split_pins",
        "org/c@",
        "candidate [1]  new/vision.gguf",
        "unknown SHA-256",
        "no match",
        "Untrusted",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn duplicate_pins_conflicting_sizes_and_incomplete_inputs_are_rejected_across_the_batch() {
    let old = inventory("org/old", vec![file("model.bin", "weight", "a")]);
    let new = inventory("org/new", vec![file("model.bin", "weight", "a")]);
    let mut alias = old.clone();
    alias["source"]["repo_id"] = "https://huggingface.co/org/old/".into();
    let refs = std::slice::from_ref(&old);
    let candidates = std::slice::from_ref(&new);
    reject(refs, std::slice::from_ref(&alias), "invalid_inventory");
    reject(&[old.clone(), alias], candidates, "invalid_inventory");
    reject(refs, &[new.clone(), new.clone()], "invalid_inventory");
    let mut conflict = inventory("org/other", vec![file("policy.txt", "other", "a")]);
    conflict["files"][0]["size_bytes"] = 42.into();
    reject(refs, &[new.clone(), conflict], "invalid_inventory");
    let mut updated = old.clone();
    updated["source"]["resolved_revision"] = "f".repeat(40).into();
    assert_eq!(
        report(refs, &[updated])["references"][0]["coverage"],
        "single_pin"
    );
    let mut incomplete = new.clone();
    incomplete["complete"] = false.into();
    reject(refs, &[incomplete], "incomplete_inventory");
}

#[test]
fn input_count_ceiling_applies_independently_to_both_sides() {
    let inputs = |group: &str| {
        (0..65)
            .map(|i| {
                inventory(
                    &format!("{group}/m{i}"),
                    vec![file("one.bin", "weight", "a")],
                )
            })
            .collect::<Vec<_>>()
    };
    let references = inputs("old");
    let candidates = inputs("new");
    let valid = report(&references[..64], &candidates[..64]);
    assert_eq!(valid["identities"].as_array().unwrap().len(), 1);
    assert_eq!(
        valid["references"][63]["full_candidates"]
            .as_array()
            .unwrap()
            .len(),
        64
    );
    reject(&references, &candidates[..1], "invalid_inventory");
    reject(&references[..1], &candidates, "invalid_inventory");
}

#[test]
fn file_limit_includes_non_payload_rows_across_both_groups() {
    let mut files = vec![file("model.bin", "weight", "a")];
    for i in 1..10_000 {
        files.push(json!({"path":format!("notes/{i}.txt"), "size_bytes":1,
                          "role":"other", "required":false, "upstream_hash":null}));
    }
    let mut inventories: Vec<_> = (0..5)
        .map(|i| inventory(&format!("org/m{i}"), files.clone()))
        .collect();
    let valid = report(&inventories[..2], &inventories[2..]);
    assert_eq!(valid["references"][1]["full_candidates"], json!([0, 1, 2]));
    inventories.push(inventory(
        "org/extra",
        vec![file("extra.txt", "other", "b")],
    ));
    reject(&inventories[..2], &inventories[2..], "invalid_inventory");
}
