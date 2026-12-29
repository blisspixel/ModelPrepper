use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

fn fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    let mut recipe: Value = serde_json::from_str(include_str!("../examples/recipe.json")).unwrap();
    recipe["runtime"]["artifact"] = json!({"retention":"retained","locator":"engine","size_bytes":2,"sha256":"44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"});
    fs::write(dir.path().join("local.json"), recipe.to_string()).unwrap();
    for name in ["a", "b"] {
        let root = dir.path().join(name);
        fs::create_dir(&root).unwrap();
        for entry in fs::read_dir("examples/readiness").unwrap() {
            let file = entry.unwrap();
            fs::copy(file.path(), root.join(file.file_name())).unwrap();
        }
        fs::write(root.join("engine"), b"{}").unwrap();
    }
    dir
}

fn run(dir: &TempDir, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path())
        .env("MODELPREPPER_TEXT", "1")
        .args([
            "survival",
            "--recipe",
            "local.json",
            "--path",
            "a",
            "--recipe",
            "local.json",
            "--path",
            "b",
        ])
        .args(extra)
        .output()
        .unwrap()
}

fn report(dir: &TempDir, extra: &[&str]) -> Value {
    let o = run(dir, &[extra, &["--json"]].concat());
    assert!(o.status.success(), "{o:?}");
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    for flag in [
        "executed",
        "network_contact",
        "transfer_authorized",
        "vault_mutated",
        "physical_independence_checked",
    ] {
        assert_eq!(v[flag], false);
    }
    v
}

#[test]
fn shared_runtime_breaks_both_copies_even_on_different_disks() {
    let dir = fixture();
    let tools = dir.path().join("tools");
    fs::create_dir(&tools).unwrap();
    fs::write(tools.join("engine"), b"{}").unwrap();
    let extra = [
        "--runtime-root",
        "tools",
        "--runtime-root",
        "tools",
        "--domain",
        "left:shared",
        "--domain",
        "right:shared",
    ];
    let v = report(&dir, &extra);
    let c = &v["capabilities"]["text-generation"];
    assert_eq!(c["complete_copies"], json!([1, 2]));
    assert_eq!(c["prior_task_passes"], json!([]));
    assert_eq!(c["single_points_of_failure"], json!(["shared"]));
    let text = String::from_utf8(run(&dir, &extra).stdout).unwrap();
    assert!(text.contains("Single points of failure: shared"), "{text}");
    fs::write(tools.join("engine"), b"xx").unwrap();
    let damaged = report(&dir, &extra);
    assert_eq!(damaged["runtime_gaps"].as_array().unwrap().len(), 1);
    assert_eq!(damaged["runtime_gaps"][0]["copies"], json!([1, 2]));
    assert_eq!(
        damaged["capabilities"]["text-generation"]["blocked_copies"],
        json!([1, 2])
    );
    assert_eq!(fs::read(tools.join("engine")).unwrap(), b"xx");
}

#[test]
fn unknown_and_distinct_domains_and_loss_of_a_shard() {
    let dir = fixture();
    let args = ["--domain", "left", "--domain", "right", "--full-hash"];
    assert!(
        report(&dir, &[])["capabilities"]["text-generation"]["single_points_of_failure"].is_null()
    );
    assert_eq!(
        report(&dir, &args)["capabilities"]["text-generation"]["single_points_of_failure"],
        json!([])
    );
    fs::remove_file(dir.path().join("a/model.safetensors")).unwrap();
    let v = report(&dir, &args);
    assert_eq!(
        v["capabilities"]["text-generation"]["single_points_of_failure"],
        json!(["right"])
    );
    assert_eq!(
        v["capabilities"]["text-generation"]["blocked_copies"],
        json!([1])
    );
    assert!(v["runtime_gaps"].as_array().unwrap().is_empty());
}

#[test]
fn reject_ambiguous_pairings_and_conflicting_labels() {
    let dir = fixture();
    for args in [
        vec!["--domain", "a"],
        vec!["--domain", "a:bad", "--domain", "b"],
        vec!["--runtime-root", "a"],
        vec![
            "--runtime-root",
            "a",
            "--runtime-root",
            "./a",
            "--domain",
            "x:x",
            "--domain",
            "y:y",
        ],
        vec!["--path", "a"],
        vec!["--domain", "a/b", "--domain", "x"],
    ] {
        let o = run(&dir, &args);
        assert!(!o.status.success(), "{args:?}");
    }
}

#[test]
fn find_existing_runtime_without_inflating_large_file_checks() {
    let dir = fixture();
    let bytes = vec![7u8; 2 * 1024 * 1024 + 1];
    fs::write(dir.path().join("a/engine"), &bytes).unwrap();
    fs::remove_file(dir.path().join("b/engine")).unwrap();
    let path = dir.path().join("local.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    doc["runtime"]["artifact"]["size_bytes"] = json!(bytes.len());
    doc["runtime"]["artifact"]["sha256"] = json!(modelprepper::plan::digest(&bytes));
    fs::write(&path, doc.to_string()).unwrap();
    let v = report(&dir, &[]);
    assert_eq!(v["runtime_gaps"][0]["matching_runtime_copies"], json!([]));
    assert_eq!(
        v["recipes"][0]["preflight"]["runtime_retention"],
        "unverified"
    );
    let v = report(&dir, &["--full-hash"]);
    assert_eq!(v["runtime_gaps"][0]["matching_runtime_copies"], json!([1]));
    assert_eq!(v["runtime_gaps"][0]["copies"], json!([2]));
    doc["runtime"]["artifact"] = json!({"retention":"named","locator":"package"});
    fs::write(&path, doc.to_string()).unwrap();
    let v = report(&dir, &[]);
    assert_eq!(v["runtime_gaps"], json!([]));
    assert_eq!(
        v["capabilities"]["text-generation"]["complete_copies"],
        json!([])
    );
}

#[test]
fn prior_task_evidence_tracks_the_recipe_and_each_local_copy() {
    let dir = fixture();
    let path = dir.path().join("local.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let original = report(&dir, &[]);
    doc["recorded_drill"] = json!({
        "schema_version":1, "recipe_digest":original["recipes"][0]["preflight"]["recipe_digest"],
        "result":"task_passed","capability":"text-generation",
        "os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "runtime_version":doc["runtime"]["version"],"network":"disabled","cache":"empty"
    });
    fs::write(&path, doc.to_string()).unwrap();
    fs::remove_file(dir.path().join("b/engine")).unwrap();
    let v = report(&dir, &["--domain", "pool", "--domain", "pool"]);
    assert_eq!(
        v["capabilities"]["text-generation"]["prior_task_passes"],
        json!([1])
    );
    assert_eq!(v["recipes"][1]["preflight"]["offline_readiness"], "stale");
    doc["runtime"]["version"] = json!("changed");
    fs::write(&path, doc.to_string()).unwrap();
    let v = report(&dir, &[]);
    assert_eq!(
        v["capabilities"]["text-generation"]["prior_task_passes"],
        json!([])
    );
    assert_eq!(
        v["capabilities"]["text-generation"]["complete_copies"],
        json!([1])
    );
}

#[test]
fn a_pointer_is_neither_a_valid_runtime_nor_a_repair_target() {
    let dir = fixture();
    let path = dir.path().join("local.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 4000000\n",
        "1".repeat(64)
    );
    doc["runtime"]["artifact"]["size_bytes"] = json!(pointer.len());
    doc["runtime"]["artifact"]["sha256"] = json!(modelprepper::plan::digest(pointer.as_bytes()));
    fs::write(&path, doc.to_string()).unwrap();
    for copy in ["a", "b"] {
        fs::write(dir.path().join(copy).join("engine"), &pointer).unwrap();
    }
    let v = report(&dir, &[]);
    assert_eq!(v["runtime_gaps"], json!([]));
    assert_eq!(
        v["capabilities"]["text-generation"]["blocked_copies"],
        json!([1, 2])
    );
    assert_eq!(
        v["recipes"][0]["preflight"]["diagnostics"][0]["reason"],
        "git_lfs_pointer"
    );
}
