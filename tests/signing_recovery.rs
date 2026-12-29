//! Recover a signed local baseline without the signing machine's files.
use modelprepper::{
    Config,
    vault::{self, SignatureAlgorithm, SignaturePolicy},
};
use serde_json::json;
use std::fs;

#[test]
fn renewed_bundle_recovers_offline_with_only_a_separate_public_anchor() {
    let original = tempfile::tempdir().unwrap();
    let root = original.path().canonicalize().unwrap();
    let volume = root.join("primary");
    let mut config = Config::default_for(root.join("catalog"), volume.clone());
    config.storage.min_free_bytes = 1024;
    vault::initialize(&config).unwrap();
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("model.bin"), b"tiny baseline").unwrap();
    let imported = vault::import_baseline(
        &config,
        &source,
        "example/offline",
        "0123456789abcdef0123456789abcdef01234567",
        "primary",
    )
    .unwrap();

    let legacy = vault::keygen(&root.join("legacy.key")).unwrap();
    let owner =
        vault::keygen_with_algorithm(&root.join("owner.key"), SignatureAlgorithm::MlDsa65).unwrap();
    // Establish trust from the key generation report, never the recovered signature.
    let recovery = tempfile::tempdir().unwrap();
    let destination = recovery.path().canonicalize().unwrap();
    let anchor = destination.join("public-anchor.json");
    let policy = json!({
        "schema_version": 1,
        "policy": "pq-required",
        "keys": [{
            "key_id": owner.key_id,
            "algorithm": owner.algorithm,
            "public_key_hex": owner.public_key_hex,
            "status": "active"
        }]
    });
    fs::write(&anchor, serde_json::to_vec(&policy).unwrap()).unwrap();
    vault::sign_bundle(&config, &imported.plan_id, &legacy.key_path).unwrap();
    let signed =
        vault::sign_bundle_with_options(&config, &imported.plan_id, &owner.key_path, true).unwrap();

    // Copy just the volume marker, payload, manifest and detached signature.
    let recovered = destination.join("restored");
    let bundle = recovered.join(imported.path.strip_prefix(&volume).unwrap());
    fs::create_dir_all(&bundle).unwrap();
    let marker = ".modelprepper-volume.json";
    fs::copy(volume.join(marker), recovered.join(marker)).unwrap();
    for name in [
        "model.bin",
        "modelprepper-bundle.json",
        vault::BUNDLE_SIG_NAME,
    ] {
        fs::copy(imported.path.join(name), bundle.join(name)).unwrap();
    }
    original.close().unwrap();
    assert!(!root.exists());

    let signature = vault::verify_bundle_signature_with_options(
        &bundle,
        None,
        SignaturePolicy::AllowLegacy,
        Some(&anchor),
    )
    .unwrap();
    assert!(signature.ok && signature.post_quantum_verified);
    assert_eq!(signature.trust_anchor_matched, Some(true));
    assert_eq!(signature.policy, "pq-required");
    assert_eq!(signature.historical_verified_count, 1);
    assert_eq!(signature.bundle_sha256, signed.bundle_sha256);
    assert!(!signature.network_contact && !signature.transfer_authorized);

    // The payload needs its own check even after the signature verifies.
    let mut config = Config::default_for(destination.join("catalog"), recovered);
    config.storage.min_free_bytes = 1024;
    let report = vault::rebuild(&config).unwrap();
    assert_eq!(report.custody_count, 1);
    assert!(report.damaged.is_empty() && report.conflicts.is_empty());
    assert!(!report.approvals_transferred && !report.transfer_authorized);
    let checked = vault::verify_sealed(&config, &imported.plan_id).unwrap();
    assert!(checked.matched);
    assert_eq!(checked.provenance, vault::PROVENANCE_LOCAL_BASELINE);
    assert_eq!(checked.offline_task, "untested");
}
