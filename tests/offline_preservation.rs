//! A protected copy remains usable when the publisher route fails and a
//! newer local revision exists. No publisher provenance is invented.
use modelprepper::{Config, vault};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const REPO: &str = "example/model";
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

fn initialize(root: &Path) -> Config {
    fs::create_dir(root).unwrap();
    let mut config = Config::default_for(root.join("catalog"), root.join("models"));
    config.storage.min_free_bytes = 1_000_000;
    vault::initialize(&config).unwrap();
    config
}

#[test]
fn blocked_update_and_archive_export_leave_the_superseded_pin_intact() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let original = root.join("original");
    let config = initialize(&original);
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("LICENSE"), "saved terms").unwrap();
    fs::write(source.join("weights.bin"), "hello-preservation").unwrap();
    let saved = vault::import_baseline(&config, &source, REPO, REVISION, "primary").unwrap();
    let plan = &saved.plan_id;
    let pin = vault::protect_plan(&config, plan, Some("first working copy")).unwrap();
    assert!(pin.sidecar_synced);
    let pins = vault::protected_plans(&config).unwrap();
    assert_eq!(pins.protected.len(), 1);
    assert_eq!(pins.protected[0].plan_id, *plan);
    fs::write(source.join("weights.bin"), "replacement").unwrap();
    vault::import_baseline(&config, &source, REPO, &"b".repeat(40), "primary").unwrap();
    fs::remove_dir_all(source).unwrap();

    // An invalid route fails before any socket is opened. The pinned request
    // must skip resolution even when the moving branch cannot be checked.
    fs::write(root.join("vault.toml"), toml::to_string(&config).unwrap()).unwrap();
    let keep = |revision: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .current_dir(&root)
            .env("HTTPS_PROXY", "http://localhost/invalid-path")
            .args([
                "keep",
                REPO,
                "--revision",
                revision,
                "--config",
                "vault.toml",
                "--apply",
                "--json",
            ])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["attempted_bytes"], 0);
        assert_eq!(report["sealed_models"], 0);
        assert_eq!(output.status.success(), revision == REVISION, "{output:?}");
        report
    };
    assert_eq!(keep("main")["results"][0]["error"]["code"], "invalid_proxy");
    let repeated = keep(REVISION);
    assert_eq!(repeated["network_contact"], false);
    assert_eq!(repeated["results"][0]["outcome"], "revision_recorded");

    let preview = vault::retention_preview(
        &config,
        vault::RetentionPolicy {
            mode: vault::RetentionMode::MakeRoom,
            keep_revisions: 1,
            stash_cap_bytes: 1,
        },
    )
    .unwrap();
    assert!(preview.stash_over_cap && !preview.removal_authorized);
    let old = preview
        .entries
        .iter()
        .find(|row| row.plan_id == *plan)
        .unwrap();
    assert_eq!(old.revision_rank, 1);
    assert_eq!(old.pool, "stash");
    assert!(old.keep_reasons.contains(&"explicitly_protected"));
    assert!(!old.candidate_for_removal);

    let checked = vault::verify_sealed(&config, plan).unwrap();
    assert!(checked.matched && !checked.network_contact);
    let bag = root.join("export");
    let exported = vault::export_bagit(&config, plan, &bag).unwrap();
    assert!(!exported.network_contact && !exported.vault_mutated);
    assert_eq!(vault::protected_plans(&config).unwrap(), pins);
    assert!(vault::verify_sealed(&config, plan).unwrap().matched);

    // The recovery process cannot use the original catalog or payload.
    fs::rename(&original, root.join("disconnected")).unwrap();
    let verified = vault::verify_bagit(&bag).unwrap();
    assert!(verified.ok && !verified.network_contact && !verified.upstream_provenance_established);
    let recovery = initialize(&root.join("recovery"));
    let restored = vault::import_bagit(&recovery, &bag, None).unwrap();
    assert_eq!(restored.provenance, vault::PROVENANCE_LOCAL_BASELINE);
    assert_eq!(restored.repo_id, REPO);
    assert_eq!(restored.resolved_revision, REVISION);
    assert_eq!(
        fs::read(restored.path.join("LICENSE")).unwrap(),
        b"saved terms"
    );
    assert_eq!(
        fs::read(restored.path.join("weights.bin")).unwrap(),
        b"hello-preservation"
    );
    let rechecked = vault::verify_sealed(&recovery, &restored.plan_id).unwrap();
    assert!(rechecked.matched && !rechecked.network_contact);
    assert_eq!(
        rechecked.verified_payload_bytes,
        checked.verified_payload_bytes
    );
    assert_eq!(rechecked.offline_task, "untested");
}
