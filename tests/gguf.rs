//! Exercise the installed CLI interface against small, self-contained bundles.
use modelprepper::plan::digest;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

const MANIFEST: &str = "modelprepper-bundle.json";
const MODEL: &str = "small.gguf";
const TEMPLATE: &str = "PRIVATE_TEMPLATE_MARKER {{ messages[0].content }}";

fn string(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend((text.len() as u64).to_le_bytes());
    bytes.extend(text.as_bytes());
}

fn model(template: Option<&str>) -> Vec<u8> {
    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend(1u64.to_le_bytes());
    bytes.extend((1 + u64::from(template.is_some())).to_le_bytes());
    let metadata = [
        ("general.architecture", Some("llama")),
        ("tokenizer.chat_template", template),
    ];
    for (key, value) in metadata {
        if let Some(value) = value {
            string(&mut bytes, key);
            bytes.extend(8u32.to_le_bytes()); // GGUF_TYPE_STRING
            string(&mut bytes, value);
        }
    }
    string(&mut bytes, "output_norm.weight");
    bytes.extend(1u32.to_le_bytes()); // one dimension
    bytes.extend(8u64.to_le_bytes());
    bytes.extend(0u32.to_le_bytes()); // GGML_TYPE_F32
    bytes.extend(0u64.to_le_bytes()); // offset from the aligned data section
    bytes.resize(bytes.len().next_multiple_of(32), 0);
    for _ in 0..8 {
        bytes.extend(1f32.to_le_bytes());
    }
    bytes
}

fn bundle(payload: &[u8]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let license = b"Synthetic fixture";
    let manifest = json!({
        "schema_version": 1,
        "bundle_id": "a".repeat(64),
        "source": {
            "endpoint": "https://huggingface.co", "repo_type": "model",
            "repo_id": "example/tiny", "requested_revision": "main",
            "resolved_revision": "b".repeat(40), "gated": false, "private": false
        },
        "profile": "selected-gguf-v1",
        "rights": {"license_id": "unknown", "status": "unverified"},
        "provenance": "local-baseline",
        "files": [
            {"path": MODEL, "size_bytes": payload.len(), "sha256": digest(payload)},
            {"path": "LICENSE", "size_bytes": license.len(), "sha256": digest(license)}
        ],
        "excluded": [], "dependencies": []
    });
    fs::write(dir.path().join(MANIFEST), manifest.to_string()).unwrap();
    fs::write(dir.path().join(MODEL), payload).unwrap();
    fs::write(dir.path().join("LICENSE"), license).unwrap();
    dir
}

fn run(root: &Path, reference: Option<&str>, text: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
    command.arg("inspect-gguf").arg("--bundle").arg(root);
    if let Some(reference) = reference {
        command.arg("--template-sha256").arg(reference);
    }
    if text {
        command.env("MODELPREPPER_TEXT", "1");
    } else {
        command.arg("--json");
    }
    let output = command.output().unwrap();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("PRIVATE_TEMPLATE_MARKER"));
    }
    output
}

fn report(root: &Path, reference: Option<&str>, status: &str) -> Value {
    let output = run(root, reference, false);
    assert_eq!(output.status.success(), status == "inspected", "{output:?}");
    let report: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(report["status"], status);
    assert_eq!(report["bundle_id"], "a".repeat(64));
    assert_eq!(report["integrity"], "not_checked");
    assert_eq!(report["runtime_authorized"], false);
    assert_eq!(report["network_contact"], false);
    assert_eq!(report["transfer_authorized"], false);
    assert_eq!(report["vault_mutated"], false);
    report
}

fn inspect(root: &Path, reference: Option<&str>, status: &str) -> Value {
    let report = report(root, reference, status);
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file["path"], MODEL);
    assert_eq!(file["status"], status);
    for key in ["reason", "template_sha256", "template_comparison"] {
        assert!(file.get(key).is_some(), "{file}");
    }
    file.clone()
}

#[test]
fn compares_template_bytes_without_disclosing_them_or_changing_the_bundle() {
    let bytes = model(Some(TEMPLATE));
    let dir = bundle(&bytes);
    let root = dir.path().canonicalize().unwrap();
    let manifest = fs::read(root.join(MANIFEST)).unwrap();
    let hash = digest(TEMPLATE.as_bytes());
    let no_ref = inspect(&root, None, "inspected");
    assert_eq!(no_ref["template_comparison"], "no_reference");
    assert_eq!(no_ref["template_sha256"], hash);
    let matched = inspect(&root, Some(&hash), "inspected");
    assert_eq!(matched["template_comparison"], "matches");
    let different = inspect(&root, Some(&digest(b"other")), "review_needed");
    assert_eq!(different["template_comparison"], "differs");
    assert_eq!(different["template_sha256"], hash);
    let terminal = run(&root, Some(&hash), true);
    assert!(terminal.status.success(), "{terminal:?}");
    let text = String::from_utf8(terminal.stdout).unwrap();
    assert!(text.contains(MODEL), "{text}");
    assert!(!text.trim_start().starts_with('{'));
    assert_eq!(fs::read(root.join(MANIFEST)).unwrap(), manifest);
    assert_eq!(fs::read(root.join(MODEL)).unwrap(), bytes);
    assert_eq!(
        fs::read(root.join("LICENSE")).unwrap(),
        b"Synthetic fixture"
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}

#[test]
fn distinguishes_absent_template_from_a_missing_model() {
    let dir = bundle(&model(None));
    let root = dir.path().canonicalize().unwrap();
    let absent = inspect(&root, None, "inspected");
    assert_eq!(absent["template_comparison"], "absent");
    assert!(absent["template_sha256"].is_null());
    let unmatched = report(&root, Some(&digest(TEMPLATE.as_bytes())), "review_needed");
    assert_eq!(unmatched["files"][0]["template_comparison"], "absent");
    fs::remove_file(root.join(MODEL)).unwrap();
    let missing = inspect(&root, None, "not_inspected");
    assert_eq!(missing["template_comparison"], "unavailable");
    assert!(!root.join(MODEL).exists());
}

#[test]
fn detects_trailing_data_even_when_the_manifest_accounts_for_it() {
    let mut bytes = model(Some(TEMPLATE));
    bytes.extend_from_slice(b"extra");
    let dir = bundle(&bytes);
    let file = inspect(&dir.path().canonicalize().unwrap(), None, "review_needed");
    assert_eq!(file["reason"], "unexplained_bytes");
}

#[test]
fn unsupported_gguf_version_is_never_reported_as_inspected() {
    let mut bytes = model(Some(TEMPLATE));
    bytes[4..8].copy_from_slice(&99u32.to_le_bytes());
    let dir = bundle(&bytes);
    let file = inspect(&dir.path().canonicalize().unwrap(), None, "unsupported");
    assert_eq!(file["reason"], "unsupported_version");
    assert_eq!(file["template_comparison"], "unavailable");
}

#[test]
fn accounts_for_each_selection_even_when_the_inspection_limit_is_reached() {
    let payload = model(Some(TEMPLATE));
    let dir = bundle(&payload);
    let root = dir.path().canonicalize().unwrap();
    let path = root.join(MANIFEST);
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let files = manifest["files"].as_array_mut().unwrap();
    for index in 0..16 {
        let mut entry = files[0].clone();
        let name = format!("part-{index:02}.gguf");
        fs::write(root.join(&name), &payload).unwrap();
        entry["path"] = json!(name);
        files.push(entry);
    }
    fs::write(path, manifest.to_string()).unwrap();
    let result = report(&root, None, "review_needed");
    assert_eq!(result["selected"], 17);
    assert_eq!(result["skipped"], 1);
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.len(), 17);
    assert!(files[..16].iter().all(|file| file["status"] == "inspected"));
    assert_eq!(files[16]["path"], MODEL);
    assert_eq!(files[16]["status"], "not_inspected");
    assert_eq!(files[16]["reason"], "file_limit");
    assert_eq!(files[16]["template_comparison"], "unavailable");
}

#[cfg(unix)]
#[test]
fn refuses_a_link_to_an_otherwise_valid_file_outside_the_bundle() {
    let bytes = model(Some(TEMPLATE));
    let dir = bundle(&bytes);
    let root = dir.path().canonicalize().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join(MODEL);
    fs::write(&target, &bytes).unwrap();
    fs::remove_file(root.join(MODEL)).unwrap();
    std::os::unix::fs::symlink(&target, root.join(MODEL)).unwrap();
    let file = inspect(&root, None, "not_inspected");
    assert_eq!(file["template_comparison"], "unavailable");
    assert!(file["template_sha256"].is_null());
    assert_eq!(fs::read(target).unwrap(), bytes);
}

#[test]
fn empty_selection_changed_size_and_non_files_are_never_inspected() {
    let dir = bundle(&model(None));
    let root = dir.path().canonicalize().unwrap();
    let path = root.join(MODEL);
    fs::write(&path, b"changed").unwrap();
    assert_eq!(
        inspect(&root, None, "not_inspected")["reason"],
        "size_changed"
    );
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        inspect(&root, None, "not_inspected")["reason"],
        "not_regular"
    );
    let manifest = root.join(MANIFEST);
    let mut doc: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    doc["files"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f["path"] != MODEL);
    fs::write(&manifest, doc.to_string()).unwrap();
    assert_eq!(report(&root, None, "not_inspected")["reason"], "no_gguf");
    assert!(!run(&root, Some("invalid"), false).status.success());
}
