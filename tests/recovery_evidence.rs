//! Match untrusted pinned inventory claims against dated, local scout observations.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

const PIN: &str = "0123456789abcdef0123456789abcdef01234567";

fn file(path: &str, role: &str, hash: &str) -> Value {
    json!({"path":path, "role":role, "required":false, "size_bytes":12,
           "upstream_hash":{"algorithm":"sha256","value":hash.repeat(64)}})
}

fn inventory(repo: &str, files: Vec<Value>) -> Value {
    let mut result: Value = serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    result["source"]["repo_id"] = repo.into();
    result["files"] = files.into();
    result["license"]["paths"] = json!([]);
    result
}

fn scout(path: &str, hash: &str) -> Value {
    let encoded = path.replace(' ', "%20");
    json!({
        "schema_version":1, "mode":"live",
        "target":{"repo":"new/model","revision":PIN,"file":path},
        "source_url":format!("https://huggingface.co/new/model/resolve/{PIN}/{encoded}"),
        "observation":{"http_status":302,"observed_unix":100,"observed_utc":"1970-01-01T00:01:40Z",
            "access":{"kind":"linked","sha256":hash.repeat(64),"size_bytes":12}},
        "network_contact":true,"transfer_authorized":false,"vault_mutated":false
    })
}

fn run(reference: &Value, candidate: &Value, scouts: &[Value]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(dir.path())
        .env("MODELPREPPER_CONFIG", "missing.toml")
        .args([
            "recovery-evidence",
            "--reference",
            "ref.json",
            "--candidate",
            "new.json",
            "--json",
        ]);
    fs::write(dir.path().join("ref.json"), reference.to_string()).unwrap();
    fs::write(dir.path().join("new.json"), candidate.to_string()).unwrap();
    for (i, report) in scouts.iter().enumerate() {
        let name = format!("scout-{i}.json");
        fs::write(dir.path().join(&name), report.to_string()).unwrap();
        cmd.arg("--scout").arg(name);
    }
    let output = cmd.output().unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2 + scouts.len());
    output
}

fn report(reference: &Value, candidate: &Value, scouts: &[Value]) -> Value {
    let result = run(reference, candidate, scouts);
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty());
    let data: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["schema_version"], 1);
    for field in [
        "network_contact",
        "vault_mutated",
        "license_verified",
        "transfer_authorized",
        "payloads_verified",
        "ranked",
    ] {
        assert_eq!(data[field], false, "{field}");
    }
    assert_eq!(data.get("workspace_bytes"), Some(&Value::Null));
    data
}

fn reject(reference: &Value, candidate: &Value, scouts: &[Value], code: &str) {
    let result = run(reference, candidate, scouts);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let data: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(data["error"]["code"], code, "{data}");
}

#[test]
fn moved_paths_and_matching_access_preserve_role_boundaries_and_terms_changes() {
    let old = inventory(
        "old/model",
        vec![
            file("w.gguf", "weight", "a"),
            file("also.gguf", "weight", "a"),
            file("p.gguf", "projector", "a"),
            file("LICENSE", "license", "b"),
        ],
    );
    let mut new = inventory(
        "new/model",
        vec![
            file("gguf/tiny model.gguf", "weight", "a"),
            file("gguf/vision.gguf", "projector", "a"),
            file("LICENSE", "license", "c"),
        ],
    );
    new["license"]["license_id"] = "other".into();
    let resolved = json!({"schema_version":1,"mode":"resolved_inventory","transfer_authorized":false,
        "inventory":new,"evidence":[{"path":"LICENSE","sha256":"c".repeat(64),"text":"sensitive license text"}]});
    let mut scouts = [
        scout("gguf/vision.gguf", "a"),
        scout("gguf/tiny model.gguf", "a"),
    ];
    scouts[1]["observation"]["http_status"] = 307.into();
    let data = report(&old, &resolved, &scouts);
    assert!(!data.to_string().contains("sensitive license text"));
    assert_eq!(data["license_evidence_changed"], true);
    assert_eq!(data["terms_files_changed"], true);
    assert_eq!(data["known_identities"], 2);
    assert_eq!(data["matched_identities"], 2);
    assert_eq!(data["linked_identities"], 2);
    assert_eq!(data["conflicting_paths"], 0);
    assert_eq!(data["unobserved_paths"], 0);
    let weights = &data["identities"][0];
    assert_eq!(weights["role"], "weight");
    assert_eq!(weights["reference_paths"], json!(["also.gguf", "w.gguf"]));
    let path = &weights["candidate_paths"][0];
    assert_eq!(path["path"], "gguf/tiny model.gguf");
    assert_eq!(path["status"], "linked");
    assert_eq!(path["observation"], scouts[1]["observation"]);
    assert_eq!(data["identities"][1]["role"], "projector");
    scouts.reverse();
    assert_eq!(report(&old, &resolved, &scouts), data);
}

#[test]
fn missing_unknown_and_unobserved_payloads_remain_distinct() {
    let mut unknown = file("legacy.gguf", "weight", "b");
    unknown["upstream_hash"] = Value::Null;
    let mut git = file("old.gguf", "projector", "b");
    git["upstream_hash"] = json!({"algorithm":"git_sha1","value":"b".repeat(40)});
    let mut policy = file("policy.txt", "policy", "c");
    policy["upstream_hash"] = Value::Null;
    let old = inventory(
        "old/model",
        vec![
            file("w.gguf", "weight", "a"),
            file("p.gguf", "projector", "a"),
            unknown,
            git,
            policy.clone(),
        ],
    );
    let new = inventory("new/model", vec![file("new.gguf", "weight", "a"), policy]);
    let data = report(&old, &new, &[]);
    assert_eq!(data["known_identities"], 2);
    assert_eq!(data["matched_identities"], 1);
    assert_eq!(data["linked_identities"], 0);
    assert_eq!(data["unobserved_paths"], 1);
    assert_eq!(data.get("terms_files_changed"), Some(&Value::Null));
    assert_eq!(
        data["unknown_paths"],
        json!([{"path":"legacy.gguf","role":"weight"},{"path":"old.gguf","role":"projector"}])
    );
    assert_eq!(
        data["identities"][0]["candidate_paths"][0]["status"],
        "unobserved"
    );
    assert_eq!(data["identities"][1]["candidate_paths"], json!([]));
}

#[test]
fn denied_paths_and_conflicting_scout_identities_never_count_as_links() {
    let old = inventory("old/model", vec![file("w.gguf", "weight", "a")]);
    let names = ["a.gguf", "b.gguf", "c.gguf", "d.gguf", "e.gguf"];
    let new = inventory(
        "new/model",
        names.iter().map(|path| file(path, "weight", "a")).collect(),
    );
    let mut scouts = names.map(|path| scout(path, "a"));
    for (i, (code, kind)) in [
        (403, "gated"),
        (404, "entry_missing"),
        (404, "revision_missing"),
    ]
    .into_iter()
    .enumerate()
    {
        scouts[i]["observation"]["http_status"] = code.into();
        scouts[i]["observation"]["access"] = json!({"kind":kind});
    }
    scouts[3]["observation"]["access"]["sha256"] = "d".repeat(64).into();
    scouts[4]["observation"]["access"]["size_bytes"] = 13.into();
    let data = report(&old, &new, &scouts);
    assert_eq!(data["known_identities"], 1);
    assert_eq!(data["matched_identities"], 1);
    assert_eq!(data["linked_identities"], 0);
    assert_eq!(data["conflicting_paths"], 2);
    let statuses: Vec<_> = data["identities"][0]["candidate_paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        [
            "gated",
            "entry_missing",
            "revision_missing",
            "identity_conflict",
            "identity_conflict"
        ]
    );
}

#[test]
fn rejects_duplicate_targets_unrelated_paths_and_invalid_observations() {
    let old = inventory("old/model", vec![file("old.gguf", "weight", "a")]);
    let new = inventory(
        "new/model",
        vec![
            file("new.gguf", "weight", "a"),
            file("extra.gguf", "weight", "b"),
        ],
    );
    reject(&old, &old, &[], "invalid_inventory");
    let valid = scout("new.gguf", "a");
    reject(
        &old,
        &new,
        &[valid.clone(), valid.clone()],
        "invalid_scout_report",
    );
    reject(
        &old,
        &new,
        &[scout("extra.gguf", "b")],
        "invalid_scout_report",
    );
    reject(
        &old,
        &new,
        &[scout("old.gguf", "a")],
        "invalid_scout_report",
    );
    for (pointer, value) in [
        ("/schema_version", json!(2)),
        ("/mode", json!("replay")),
        ("/mode", json!("preview")),
        ("/source_url", json!("https://example.invalid/other")),
        ("/observation/observed_unix", json!(101)),
        ("/observation/observed_utc", json!("yesterday")),
        ("/observation/http_status", json!(404)),
        ("/observation/access/sha256", json!("bad")),
        ("/observation/access/size_bytes", json!(0)),
    ] {
        let mut broken = valid.clone();
        *broken.pointer_mut(pointer).unwrap() = value;
        reject(&old, &new, &[broken], "invalid_scout_report");
    }
    for (field, old_value, new_value) in [
        ("repo", "new/model", "other/model"),
        ("revision", PIN, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    ] {
        let mut wrong = valid.clone();
        wrong["target"][field] = new_value.into();
        wrong["source_url"] = valid["source_url"]
            .as_str()
            .unwrap()
            .replace(old_value, new_value)
            .into();
        reject(&old, &new, &[wrong], "invalid_scout_report");
    }
}

#[test]
fn scout_ceiling_counts_distinct_candidate_paths() {
    let old = inventory("old/model", vec![file("old.gguf", "weight", "a")]);
    let paths: Vec<_> = (0..257).map(|i| format!("m{i}.gguf")).collect();
    let new = inventory(
        "new/model",
        paths.iter().map(|p| file(p, "weight", "a")).collect(),
    );
    let scouts: Vec<_> = paths.iter().map(|p| scout(p, "a")).collect();
    let data = report(&old, &new, &scouts[..256]);
    assert_eq!(data["linked_identities"], 1);
    assert_eq!(data["unobserved_paths"], 1);
    reject(&old, &new, &scouts, "invalid_scout_report");
}

#[test]
fn a_link_on_one_alias_does_not_erase_conflicts_or_unsupported_paths() {
    let old = inventory("old/model", vec![file("old.gguf", "weight", "a")]);
    let new = inventory(
        "new/model",
        vec![
            file("a.bin", "weight", "a"),
            file("b.gguf", "weight", "a"),
            file("c.safetensors", "weight", "a"),
        ],
    );
    let data = report(
        &old,
        &new,
        &[scout("b.gguf", "a"), scout("c.safetensors", "b")],
    );
    assert_eq!(data["linked_identities"], 1);
    assert_eq!(data["conflicting_paths"], 1);
    assert_eq!(data["unsupported_paths"], 1);
    assert_eq!(data["unobserved_paths"], 0);
    assert_eq!(
        data["identities"][0]["candidate_paths"][0]["status"],
        "unsupported"
    );
}

#[test]
fn scout_objects_cannot_be_replaced_by_positional_arrays_or_oversized_inputs() {
    let old = inventory("old/model", vec![file("old.gguf", "weight", "a")]);
    let new = inventory("new/model", vec![file("new.gguf", "weight", "a")]);
    let valid = scout("new.gguf", "a");
    let target = json!(["new/model", PIN, "new.gguf"]);
    let observation = json!([
        100,
        "1970-01-01T00:01:40Z",
        302,
        valid["observation"]["access"]
    ]);
    let array = json!([
        1,
        valid["target"],
        valid["source_url"],
        "live",
        valid["observation"]
    ]);
    for (key, value) in [("target", target), ("observation", observation)] {
        let mut malformed = valid.clone();
        malformed[key] = value;
        reject(&old, &new, &[malformed], "invalid_scout_report");
    }
    reject(&old, &new, &[array], "invalid_scout_report");
    let mut large = valid;
    large["unused"] = "a".repeat(65_536).into();
    reject(&old, &new, &[large], "file_too_large");
}

#[cfg(unix)]
#[test]
fn linked_scout_input_is_rejected_even_as_a_valid_observation() {
    let dir = tempfile::tempdir().unwrap();
    for (name, repo) in [("ref.json", "old/model"), ("new.json", "new/model")] {
        let doc = inventory(repo, vec![file("w.gguf", "weight", "a")]);
        fs::write(dir.path().join(name), doc.to_string()).unwrap();
    }
    fs::write(
        dir.path().join("access.json"),
        scout("w.gguf", "a").to_string(),
    )
    .unwrap();
    std::os::unix::fs::symlink("access.json", dir.path().join("link.json")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path())
        .args([
            "recovery-evidence",
            "--reference",
            "ref.json",
            "--candidate",
            "new.json",
            "--scout",
            "link.json",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let error: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["error"]["code"], "symlink_rejected");
}
