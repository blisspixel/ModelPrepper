//! Offline comparison through the public CLI. Inputs are claims, never a grant.
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn file(path: &str, role: &str, size: u64, hash: Option<&str>) -> Value {
    let hash = hash.map(|value| {
        let algorithm = if value.len() == 40 {
            "git_sha1"
        } else {
            "sha256"
        };
        json!({"algorithm": algorithm, "value": value})
    });
    json!({"path":path, "role":role, "size_bytes":size, "required":true, "upstream_hash":hash})
}

fn weight(path: &str, digit: &str, size: u64) -> Value {
    file(path, "weight", size, Some(&digit.repeat(64)))
}

fn inventory(files: Vec<Value>) -> Value {
    let mut input: Value = serde_json::from_str(include_str!("fixtures/inventory.json")).unwrap();
    input["files"] = files.into();
    input["license"]["paths"] = json!([]);
    input
}

fn resolution(input: &Value) -> Value {
    json!({
        "schema_version":1,
        "mode":"resolved_inventory",
        "transfer_authorized":false,
        "inventory":input,
        "evidence":[{"path":"LICENSE", "sha256":"9".repeat(64), "text":"untrusted evidence text"}],
        "terms_not_captured":[{"path":"USE_POLICY.md","reason":"not_utf8"}],
        "hub_repo_id":"a".repeat(24),
        "hub_created_at":"2026-12-01T00:00:00Z"
    })
}

fn run(previous: &Path, current: &Path, text: bool) -> Output {
    run_select(previous, current, text, &[], false)
}

fn run_select(previous: &Path, current: &Path, text: bool, paths: &[&str], alert: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    cmd.current_dir(previous.parent().unwrap())
        .arg("compare-inventories")
        .arg("--previous")
        .arg(previous)
        .arg("--current")
        .arg(current)
        .env("MODELPREPPER_TEXT", "1");
    for path in paths {
        cmd.arg("--select").arg(path);
    }
    if alert {
        cmd.arg("--fail-on-selected-change");
    }
    if !text {
        cmd.arg("--json");
    }
    cmd.output().unwrap()
}

fn invoke(previous: &Value, current: &Value, text: bool) -> Output {
    invoke_select(previous, current, text, &[], false)
}

fn invoke_select(
    previous: &Value,
    current: &Value,
    text: bool,
    paths: &[&str],
    alert: bool,
) -> Output {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let old = root.join("previous.json");
    let new = root.join("current.json");
    let before = previous.to_string();
    let after = current.to_string();
    fs::write(&old, &before).unwrap();
    fs::write(&new, &after).unwrap();
    let output = run_select(&old, &new, text, paths, alert);
    assert_eq!(fs::read_to_string(old).unwrap(), before);
    assert_eq!(fs::read_to_string(new).unwrap(), after);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    output
}

fn compare(previous: &Value, current: &Value) -> Value {
    compare_select(previous, current, &[])
}

fn compare_select(previous: &Value, current: &Value, paths: &[&str]) -> Value {
    let output = invoke_select(previous, current, false, paths, false);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    for key in [
        "transfer_authorized",
        "license_verified",
        "network_contact",
        "vault_mutated",
    ] {
        assert_eq!(report[key], false, "{key}");
    }
    assert_eq!(report.get("workspace_bytes"), Some(&Value::Null));
    if !paths.is_empty() {
        let alert = invoke_select(previous, current, false, paths, true);
        assert_eq!(
            alert.status.success(),
            report["selected_gguf"]["same_paths_and_payloads"] == true
        );
        assert!(alert.stderr.is_empty());
        let mut expected = report.clone();
        assert!(expected.get("ok").is_none());
        if !alert.status.success() {
            expected["ok"] = json!(false);
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&alert.stdout).unwrap(),
            expected
        );
    }
    report
}

fn text(previous: &Value, current: &Value) -> String {
    let output = invoke(previous, current, true);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn rejected(output: Output, code: &str) {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

fn gguf(files: Vec<Value>) -> Value {
    let mut input = inventory(files);
    input["layout"] = "gguf-v1".into();
    input
}

#[test]
fn selected_split_expands_in_its_directory_and_preserves_the_full_comparison() {
    let first = "q/model-00001-of-00002.gguf";
    let second = "q/model-00002-of-00002.gguf";
    let old = gguf(vec![
        weight(second, "b", 8),
        weight("model-00001-of-00002.gguf", "c", 10),
        weight(first, "a", 7),
        weight("extra.gguf", "d", 5),
    ]);
    let mut new = old.clone();
    new["files"][0]["required"] = false.into();
    new["files"][1] = weight("model-00001-of-00002.gguf", "e", 10);
    new["source"]["gated"] = true.into();
    new["license"]["license_id"] = "apache-2.0".into();
    new["source"]["resolved_revision"] = "f".repeat(40).into();
    let old = resolution(&old);
    let plain = compare(&old, &new);
    assert!(plain.get("selected_gguf").is_none());
    let report = compare_select(&old, &new, &[second, "extra.gguf"]);
    assert_eq!(
        report["selected_gguf"],
        json!({
            "paths":["extra.gguf",first,second],"previous_bytes":20,
            "same_paths_and_payloads":true,"changed_paths":[],"unknown_paths":[]
        })
    );
    for key in [
        "changes",
        "previous",
        "current",
        "shared_weights",
        "shared_weight_bytes",
    ] {
        assert_eq!(report[key], plain[key], "{key}");
    }
    assert_eq!(report["changes"].as_array().unwrap().len(), 2);
    assert_eq!(report["access_flags_changed"], true);
    assert_eq!(report["license_evidence_changed"], true);
    assert_eq!(compare_select(&old, &new, &["extra.gguf", first]), report);

    // The missing member was never named explicitly.
    new["files"].as_array_mut().unwrap().remove(2);
    let missing = compare_select(&old, &new, &[second]);
    assert_eq!(missing["selected_gguf"]["changed_paths"], json!([first]));
    assert_eq!(missing["selected_gguf"]["same_paths_and_payloads"], false);
}

#[test]
fn selected_gguf_needs_sha256_and_known_changes_outweigh_unknowns() {
    let old = gguf(vec![
        file("git.gguf", "weight", 10, Some(&"1".repeat(40))),
        weight("role.gguf", "a", 10),
        weight("changed.gguf", "b", 10),
        weight("size.gguf", "c", 10),
        weight("unknown.gguf", "d", 10),
    ]);
    let mut new = old.clone();
    new["files"][1]["role"] = "projector".into();
    new["files"][2] = weight("changed.gguf", "e", 10);
    new["files"][3] = file("size.gguf", "weight", 11, None);
    new["files"][4]["upstream_hash"] = Value::Null;
    let unknown = compare_select(&old, &new, &["unknown.gguf", "git.gguf"]);
    assert_eq!(
        unknown["selected_gguf"],
        json!({
            "paths":["git.gguf","unknown.gguf"],"previous_bytes":20,
            "same_paths_and_payloads":null,"changed_paths":[],"unknown_paths":["git.gguf","unknown.gguf"]
        })
    );
    let all = compare_select(
        &old,
        &new,
        &["role.gguf", "size.gguf", "changed.gguf", "git.gguf"],
    );
    assert_eq!(
        all["selected_gguf"],
        json!({
            "paths":["changed.gguf","git.gguf","role.gguf","size.gguf"],"previous_bytes":40,
            "same_paths_and_payloads":false,"changed_paths":["changed.gguf","role.gguf","size.gguf"],
            "unknown_paths":["git.gguf"]
        })
    );
}

#[test]
fn selected_gguf_accepts_projectors_and_requires_exact_complete_previous_paths() {
    let old = gguf(vec![
        weight("tiny.gguf", "a", 10),
        weight("partial-00001-of-00002.gguf", "b", 7),
        file("mmproj.gguf", "projector", 9, Some(&"c".repeat(64))),
        weight("model.safetensors", "d", 11),
    ]);
    let mut new = old.clone();
    new["files"].as_array_mut().unwrap().extend([
        weight("new.gguf", "f", 10),
        weight("partial-00002-of-00002.gguf", "e", 8),
    ]);
    let result = compare_select(&old, &new, &["tiny.gguf", "mmproj.gguf"]);
    assert_eq!(
        result["selected_gguf"],
        json!({
            "paths":["mmproj.gguf","tiny.gguf"],"previous_bytes":19,
            "same_paths_and_payloads":true,"changed_paths":[],"unknown_paths":[]
        })
    );
    let no_paths = invoke_select(&old, &new, false, &[], true);
    assert!(!no_paths.status.success());
    assert!(no_paths.stdout.is_empty());
    for invalid in [
        "new.gguf",
        "Tiny.gguf",
        "partial-00001-of-00002.gguf",
        "model.safetensors",
    ] {
        let out = invoke_select(&old, &new, false, &["mmproj.gguf", invalid], false);
        rejected(out, "invalid_selection");
    }
}

#[test]
fn selected_gguf_bounds_requests_and_counts_each_selected_path() {
    let names: Vec<_> = (0..65).map(|i| format!("variant-{i}.gguf")).collect();
    let many = gguf(names.iter().map(|name| weight(name, "a", 10)).collect());
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    let limit = compare_select(&many, &many, &paths[..64]);
    assert_eq!(
        limit["selected_gguf"]["paths"].as_array().unwrap().len(),
        64
    );
    assert_eq!(limit["selected_gguf"]["previous_bytes"], 640);
    let excess = invoke_select(&many, &many, false, &paths, false);
    rejected(excess, "invalid_selection");
}

#[test]
fn renamed_and_repeated_weights_are_counted_once_across_distinct_repositories() {
    let mut old = inventory(vec![
        weight("second.safetensors", "b", 7),
        weight("copy.safetensors", "a", 10),
        weight("first.safetensors", "a", 10),
        weight("unshared.safetensors", "c", 30),
    ]);
    let mut new = inventory(vec![
        weight("z.safetensors", "a", 10),
        weight("b.safetensors", "b", 7),
        weight("a.safetensors", "a", 10),
        file("mmproj.gguf", "projector", 30, Some(&"c".repeat(64))),
    ]);
    new["source"]["repo_id"] = "example/variant".into();
    new["source"]["resolved_revision"] = "f".repeat(40).into();
    new["source"]["gated"] = true.into();
    let report = compare(&old, &new);
    assert_eq!(report["same_repo_name"], false);
    assert_eq!(report["access_flags_changed"], true);
    assert_eq!(report["previous"]["repo_id"], "example/model");
    assert_eq!(report["current"]["repo_id"], "example/variant");
    assert_eq!(report["previous"]["weight_paths"], 4);
    assert_eq!(report["current"]["weight_paths"], 3);
    assert_eq!(report["current"]["weights_without_sha256"], 0);
    assert_eq!(report["shared_weight_bytes"], 17);
    assert_eq!(
        report["shared_weights"],
        json!([
            {"sha256":"a".repeat(64),"size_bytes":10,"previous_paths":["copy.safetensors","first.safetensors"],"current_paths":["a.safetensors","z.safetensors"]},
            {"sha256":"b".repeat(64),"size_bytes":7,"previous_paths":["second.safetensors"],"current_paths":["b.safetensors"]}
        ])
    );
    assert_eq!(report["changes"].as_array().unwrap().len(), 8);
    old["files"].as_array_mut().unwrap().reverse();
    new["files"].as_array_mut().unwrap().reverse();
    assert_eq!(compare(&old, &new), report);
    let body = text(&old, &new);
    for expected in [
        "Shared weights",
        "Access flags changed",
        "first.safetensors",
        "a.safetensors",
        old["source"]["resolved_revision"].as_str().unwrap(),
        new["source"]["resolved_revision"].as_str().unwrap(),
    ] {
        assert!(body.contains(expected), "{body}");
    }
}

#[test]
fn changes_distinguish_bytes_from_metadata_and_unknown_hashes() {
    let old = inventory(vec![
        weight("same.safetensors", "a", 10),
        weight("edit.safetensors", "b", 10),
        file("config.json", "config", 4, Some(&"c".repeat(40))),
        file("tokenizer.json", "tokenizer", 4, Some(&"d".repeat(40))),
        file("template.jinja", "template", 4, None),
        file("size.json", "other", 4, None),
        file("readme.md", "documentation", 4, Some(&"e".repeat(40))),
        weight("absent.safetensors", "f", 8),
        weight("other.safetensors", "4", 6),
        file("missing.safetensors", "weight", 5, None),
        file("legacy.safetensors", "weight", 7, Some(&"1".repeat(40))),
    ]);
    let mut new = old.clone();
    new["source"]["resolved_revision"] = "3".repeat(40).into();
    new["source"]["private"] = true.into();
    let files = &mut new["files"];
    files[1] = weight("edit.safetensors", "2", 10);
    files[2]["upstream_hash"]["value"] = "2".repeat(40).into();
    files[3]["required"] = false.into();
    files[5]["size_bytes"] = 5.into();
    files[6]["role"] = "other".into();
    files[7] = weight("added.safetensors", "5", 8);
    files[8]["upstream_hash"] = Value::Null;
    files[9] = weight("missing.safetensors", "6", 5);
    files[10] = weight("legacy.safetensors", "7", 7);
    let report = compare(&old, &new);
    assert_eq!(report["same_repo_name"], true);
    assert_eq!(report["access_flags_changed"], true);
    assert_eq!(report["unchanged"], 1);
    assert_eq!(report["previous"]["weights_without_sha256"], 2);
    assert_eq!(report["current"]["weights_without_sha256"], 1);
    assert_eq!(report["shared_weight_bytes"], 10);
    let rows = report["changes"].as_array().unwrap();
    let statuses: Vec<_> = rows
        .iter()
        .map(|row| (&row["path"], &row["status"]))
        .collect();
    assert_eq!(
        json!(statuses),
        json!([
            ["absent.safetensors", "absent"],
            ["added.safetensors", "added"],
            ["config.json", "changed"],
            ["edit.safetensors", "changed"],
            ["legacy.safetensors", "unknown"],
            ["missing.safetensors", "unknown"],
            ["other.safetensors", "unknown"],
            ["readme.md", "metadata_changed"],
            ["size.json", "changed"],
            ["template.jinja", "unknown"],
            ["tokenizer.json", "metadata_changed"]
        ])
    );
    assert_eq!(rows[0]["previous"], old["files"][7]);
    assert_eq!(rows[0].get("current"), Some(&Value::Null));
    assert_eq!(rows[1].get("previous"), Some(&Value::Null));
    assert_eq!(rows[1]["current"], new["files"][7]);
    assert_eq!(rows[3]["previous"], old["files"][1]);
    assert_eq!(rows[3]["current"], new["files"][1]);
    let body = text(&old, &new);
    for expected in [
        "metadata changed",
        "unknown",
        "edit.safetensors",
        "required",
        "optional",
    ] {
        assert!(body.contains(expected), "{body}");
    }
}

#[test]
fn reported_terms_and_base_metadata_are_separate_from_content_and_permission() {
    let mut old = inventory(vec![
        file("LICENSE", "license", 10, Some(&"a".repeat(40))),
        file("NOTICE", "notice", 12, Some(&"b".repeat(40))),
        file("USE_POLICY.md", "policy", 14, Some(&"c".repeat(40))),
        file("tok/tokenizer.json", "tokenizer", 15, Some(&"d".repeat(40))),
        file(
            "tok/tokenizer_config.json",
            "tokenizer",
            16,
            Some(&"e".repeat(40)),
        ),
    ]);
    old["license"]["paths"] = json!(["NOTICE", "LICENSE"]);
    old["base"] = json!({"repo_id":"example/base","revision":"5".repeat(40),"license_paths":["NOTICE","LICENSE"]});
    let mut new = old.clone();
    new["source"]["repo_id"] = "https://huggingface.co/example/model/".into();
    new["base"]["repo_id"] = "https://huggingface.co/example/base".into();
    new["base"]["license_paths"] = json!(["LICENSE", "NOTICE"]);
    new["license"]["paths"] = json!(["LICENSE", "NOTICE"]);
    let same = compare(&resolution(&old), &new);
    assert_eq!(same["same_repo_name"], true);
    assert_eq!(same["unchanged"], 5);
    assert_eq!(same["changes"], json!([]));
    assert_eq!(same["shared_weights"], json!([]));
    assert_eq!(same["shared_weight_bytes"], 0);
    for key in [
        "base_changed",
        "terms_files_changed",
        "license_evidence_changed",
        "access_flags_changed",
        "layout_changed",
        "tokenizer_directory_changed",
    ] {
        assert_eq!(same[key], false, "{key}");
    }
    assert!(!same.to_string().contains("untrusted evidence text"));
    assert!(text(&old, &new).contains("5 unchanged"));
    new["files"][1]["required"] = false.into();
    let metadata = compare(&old, &new);
    assert_eq!(metadata["changes"][0]["status"], "metadata_changed");
    assert_eq!(metadata["terms_files_changed"], false);
    new["files"][1]["required"] = true.into();
    new["files"][2]["role"] = "other".into();
    let reclassified = compare(&old, &new);
    assert_eq!(reclassified["changes"][0]["status"], "metadata_changed");
    assert_eq!(reclassified["terms_files_changed"], true);
    new["files"][2]["role"] = "policy".into();
    new["files"][2]["upstream_hash"] = Value::Null;
    let unknown = compare(&old, &new);
    assert_eq!(unknown.get("terms_files_changed"), Some(&Value::Null));
    assert!(text(&old, &new).contains("Terms file identity unknown"));
    new["files"][0]["upstream_hash"]["value"] = "f".repeat(40).into();
    let changed = compare(&old, &new);
    assert_eq!(changed["terms_files_changed"], true);
    assert_eq!(changed["license_evidence_changed"], false);
    new["license"]["paths"] = json!(["LICENSE"]);
    assert_eq!(compare(&old, &new)["license_evidence_changed"], true);
    new["license"]["paths"] = old["license"]["paths"].clone();
    new["license"]["status"] = "matched".into();
    let claimed = compare(&old, &resolution(&new));
    assert_eq!(claimed["license_evidence_changed"], true);
    assert_eq!(claimed["current"]["reported_license_status"], "matched");
    new["license"]["status"] = "unreviewed".into();
    new["license"]["license_id"] = "apache-2.0".into();
    new["base"]["revision"] = "6".repeat(40).into();
    new["layout"] = "gguf-v1".into();
    new["tokenizer_directory"] = "tok".into();
    let body = text(&old, &new);
    for expected in [
        "Terms files changed",
        "License evidence changed",
        "Declared base changed",
        "Layout changed",
        "Tokenizer directory changed",
    ] {
        assert!(body.contains(expected), "{body}");
    }
    let changed = compare(&old, &new);
    for key in [
        "base_changed",
        "license_evidence_changed",
        "layout_changed",
        "tokenizer_directory_changed",
    ] {
        assert_eq!(changed[key], true, "{key}");
    }
}

#[test]
fn same_name_does_not_silence_repository_identity_changes() {
    let raw = inventory(vec![weight("model.safetensors", "a", 1)]);
    let old = resolution(&raw);
    let mut new = old.clone();
    let stable = compare(&old, &new);
    assert_eq!(stable["hub_repo_id_changed"], false);
    assert_eq!(stable["hub_created_at_changed"], false);
    assert!(!text(&old, &new).contains("conflicting Hub identity"));
    new["hub_created_at"] = "2026-12-02T00:00:00Z".into();
    assert!(text(&old, &new).contains("conflicting Hub identity"));
    new["hub_repo_id"] = "b".repeat(24).into();
    assert!(text(&old, &new).contains("conflicting Hub identity"));
    let replaced = compare(&old, &new);
    assert_eq!(replaced["same_repo_name"], true);
    assert_eq!(replaced["hub_repo_id_changed"], true);
    assert_eq!(replaced["hub_created_at_changed"], true);
    assert_eq!(replaced["unchanged"], 1);
    let missing = compare(&new, &raw);
    assert!(text(&new, &raw).contains("ID comparison unavailable"));
    assert_eq!(missing.get("hub_repo_id_changed"), Some(&Value::Null));
    assert_eq!(missing.get("hub_created_at_changed"), Some(&Value::Null));
}

#[test]
fn conflicting_sizes_and_overflow_are_refused() {
    for hash in ["1".repeat(64), "2".repeat(40)] {
        let old = inventory(vec![file("old.bin", "weight", 1, Some(&hash))]);
        let new = inventory(vec![file("new.bin", "weight", 2, Some(&hash))]);
        rejected(invoke(&old, &new, false), "invalid_inventory");
    }
    let too_large = inventory(vec![
        weight("a.gguf", "a", u64::MAX),
        weight("b.gguf", "b", 1),
    ]);
    rejected(invoke(&too_large, &too_large, false), "invalid_inventory");
}

#[test]
fn incomplete_or_forged_inputs_cannot_back_a_comparison() {
    let valid = inventory(vec![weight("a.gguf", "a", 1)]);
    let wrapper = resolution(&valid);
    rejected(invoke(&json!([]), &valid, false), "invalid_inventory");
    for (pointer, value, code) in [
        ("/schema_version", json!(2), "unsupported_schema"),
        ("/mode", json!("review"), "invalid_inventory"),
        (
            "/hub_repo_id",
            json!("not-an-id"),
            "invalid_source_metadata",
        ),
        ("/hub_created_at", json!(""), "invalid_source_metadata"),
        (
            "/hub_created_at",
            json!("x".repeat(65)),
            "invalid_source_metadata",
        ),
        (
            "/hub_created_at",
            json!("bad\nvalue"),
            "invalid_source_metadata",
        ),
        ("/transfer_authorized", json!(true), "invalid_inventory"),
        ("/evidence", json!([{}]), "invalid_inventory"),
        ("/inventory/complete", json!(false), "incomplete_inventory"),
        (
            "/inventory/source/resolved_revision",
            json!("main"),
            "invalid_hash",
        ),
        ("/inventory/files/0/path", json!("../escape"), "unsafe_path"),
        (
            "/inventory/files/0/upstream_hash/value",
            json!("4".repeat(40)),
            "invalid_hash",
        ),
    ] {
        let mut bad = wrapper.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        rejected(invoke(&valid, &bad, false), code);
    }
    for mut bad in [valid.clone(), wrapper] {
        bad["extra"] = true.into();
        rejected(invoke(&bad, &valid, false), "invalid_inventory");
    }
    let mut duplicate = valid.clone();
    duplicate["files"]
        .as_array_mut()
        .unwrap()
        .push(weight("A.gguf", "a", 1));
    rejected(invoke(&duplicate, &valid, false), "path_collision");
}

#[test]
fn inventory_size_and_path_limits_apply_before_comparison() {
    let valid = inventory(vec![]);
    let mut oversized = inventory(
        (0..10_001)
            .map(|i| file(&format!("{i}.bin"), "other", 1, None))
            .collect(),
    );
    rejected(invoke(&oversized, &valid, false), "invalid_inventory");
    let paths: Vec<_> = (0..17).map(|i| format!("LICENSE-{i}")).collect();
    oversized = inventory(
        paths
            .iter()
            .map(|name| file(name, "license", 1, None))
            .collect(),
    );
    oversized["license"]["paths"] = json!(paths);
    rejected(invoke(&valid, &oversized, false), "invalid_inventory");
    let mut base = valid.clone();
    base["base"] = json!({"repo_id":"example/base","license_paths":paths});
    rejected(invoke(&base, &valid, false), "invalid_inventory");

    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("input.json");
    fs::write(&path, format!("\u{feff}{valid}")).unwrap();
    let big = root.join("big.json");
    rejected(run(&path, &big, false), "filesystem_unreadable");
    rejected(run(&path, &root, false), "filesystem_unreadable");
    fs::File::create(&big)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    rejected(run(&path, &big, false), "file_too_large");
    #[cfg(unix)]
    {
        let link = root.join("linked.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        rejected(run(&link, &path, false), "symlink_rejected");
    }
}

#[test]
fn nested_tensor_hints_cover_both_sides_without_promoting_weight_claims() {
    let mut old = inventory(vec![
        file("experts/a.safetensors", "other", 7, Some(&"1".repeat(64))),
        file("experts/b.SAFETENSORS", "other", 8, None),
        file("experts/c.safetensors", "other", 9, Some(&"2".repeat(64))),
        file("model.safetensors.index.json", "other", 10, None),
        weight("model.safetensors", "a", 4),
    ]);
    let mut new = old.clone();
    new["files"][0] = file("experts/a.safetensors", "other", 7, Some(&"3".repeat(64)));
    new["files"]
        .as_array_mut()
        .unwrap()
        .push(file("extra.safetensors", "other", 11, None));
    old["files"]
        .as_array_mut()
        .unwrap()
        .push(file("prior.safetensors", "other", 12, None));
    let report = compare(&old, &new);
    for side in ["previous", "current"] {
        assert_eq!(report[side]["unclassified_safetensors_paths"], 4);
        assert_eq!(report[side]["weight_paths"], 1);
    }
    assert_eq!(
        report["unclassified_safetensors_to_review"],
        json!([
            "experts/a.safetensors",
            "experts/b.SAFETENSORS",
            "extra.safetensors",
            "prior.safetensors"
        ])
    );
    assert_eq!(report["shared_weight_bytes"], 4);
    assert!(text(&old, &new).contains("Unclassified Safetensors to review  4"));
}
