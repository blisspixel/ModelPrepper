use super::*;
use crate::{
    fixture::{Server, response},
    hub::{CapturedEvidence, Resolution},
    inventory::{
        EvidenceStatus, HashAlgorithm, Inventory, LicenseEvidence, Role, SourceFile, UpstreamHash,
    },
    plan::{Blocker, digest},
    transfer::KernelSocketBuffers,
    vault::{PROVENANCE_RANGED_HTTPS, initialize, status},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const LICENSE: &[u8] = b"\
MIT License\n\
\n\
Copyright (c) 2026 Example\n\
\n\
Permission is hereby granted, free of charge, to any person obtaining a copy of this software \
and associated documentation files (the \"Software\"), to deal in the Software without \
restriction, including without limitation the rights to use, copy, modify, merge, publish, \
distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the \
Software is furnished to do so, subject to the following conditions:\n\
\n\
The above copyright notice and this permission notice shall be included in all copies or \
substantial portions of the Software.\n\
\n\
THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING \
BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND \
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, \
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, \
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.\n";

fn setup() -> (tempfile::TempDir, crate::Config, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let mut config = crate::Config::default_for(root.join("catalog"), root.join("primary"));
    config.storage.min_free_bytes = 1024 * 1024;
    config.volumes.push(crate::config::Volume {
        label: "backup".into(),
        path: root.join("backup"),
    });
    initialize(&config).unwrap();
    (dir, config, root.join("stage"))
}

fn kernel() -> KernelSocketBuffers {
    KernelSocketBuffers {
        receive_bytes: 16_384,
        send_bytes: 32_768,
    }
}

fn source() -> crate::inventory::Source {
    crate::inventory::Source {
        endpoint: "https://huggingface.co".into(),
        repo_type: "model".into(),
        repo_id: "example/model".into(),
        requested_revision: "main".into(),
        resolved_revision: REVISION.into(),
        gated: false,
        private: false,
    }
}

fn bodies() -> Vec<(&'static str, &'static [u8], Role)> {
    vec![
        ("LICENSE", LICENSE, Role::License),
        (
            "chat_template.jinja",
            include_bytes!("../../../examples/readiness/chat_template.jinja"),
            Role::Template,
        ),
        (
            "config.json",
            include_bytes!("../../../examples/readiness/config.json"),
            Role::Config,
        ),
        (
            "model.safetensors",
            include_bytes!("../../../examples/readiness/model.safetensors"),
            Role::Weight,
        ),
        (
            "tokenizer.json",
            include_bytes!("../../../examples/readiness/tokenizer.json"),
            Role::Tokenizer,
        ),
    ]
}

fn files() -> Vec<SourceFile> {
    bodies()
        .into_iter()
        .map(|(path, bytes, role)| SourceFile {
            path: path.into(),
            size_bytes: bytes.len() as u64,
            upstream_hash: Some(UpstreamHash {
                algorithm: HashAlgorithm::Sha256,
                value: digest(bytes),
            }),
            role,
            required: true,
        })
        .collect()
}

fn inventory() -> Inventory {
    Inventory {
        schema_version: 1,
        source: source(),
        complete: true,
        layout: "transformers-safetensors-v1".into(),
        license: LicenseEvidence {
            license_id: "mit".into(),
            status: EvidenceStatus::Matched,
            paths: vec!["LICENSE".into()],
        },
        files: files(),
        base: None,
        tokenizer_directory: None,
    }
}

fn granted(config: &crate::Config, requested: &str) -> crate::vault::Proposal {
    let catalog = super::super::open_catalog(config, false).unwrap();
    let current = super::super::report(&catalog, config).unwrap();
    let volume = current
        .volumes
        .iter()
        .find(|volume| volume.label == config.storage.default_volume)
        .unwrap();
    let mut inventory = inventory();
    inventory.source.requested_revision = requested.into();
    let proposal = super::super::review::save(
        &catalog,
        config,
        Resolution {
            schema_version: 1,
            mode: "resolved_inventory",
            transfer_authorized: false,
            terms_not_captured: Vec::new(),
            hub_repo_id: None,
            hub_created_at: None,
            inventory,
            evidence: vec![CapturedEvidence {
                path: "LICENSE".into(),
                sha256: digest(LICENSE),
                text: String::from_utf8(LICENSE.to_vec()).unwrap(),
            }],
        },
        (
            current.vault_id,
            volume.volume_id.clone(),
            volume.available_bytes.unwrap(),
        ),
    )
    .unwrap();
    drop(catalog);
    assert_eq!(
        proposal.review.blockers,
        vec![Blocker::TransferBackendUnqualified]
    );
    super::super::grant::record_grant_with(config, &proposal.plan_id, kernel()).unwrap();
    proposal
}

fn ranged(body: &[u8]) -> Vec<u8> {
    let headers = format!(
        "Content-Range: bytes 0-{}/{}\r\n",
        body.len() - 1,
        body.len()
    );
    response(206, &headers, body)
}

fn seal(config: &crate::Config, stage: &Path) -> crate::vault::Proposal {
    seal_requested(config, stage, "main")
}

fn seal_requested(config: &crate::Config, stage: &Path, requested: &str) -> crate::vault::Proposal {
    let proposal = granted(config, requested);
    let order: Vec<&[u8]> = bodies().into_iter().map(|(_, body, _)| body).collect();
    let server = Server::new(order.iter().copied().map(ranged).collect());
    super::super::seal::fetch_with(
        config,
        &proposal.plan_id,
        stage,
        &crate::http::Http::fixture(&server.origin),
        &server.origin,
        kernel(),
        None,
    )
    .unwrap();
    let _ = server.finish();
    proposal
}

fn count(config: &crate::Config, sql: &str) -> i64 {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog.db.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn delete_catalog(config: &crate::Config) {
    for name in [
        "catalog.sqlite3",
        "catalog.sqlite3-wal",
        "catalog.sqlite3-shm",
        "catalog.sqlite3-journal",
    ] {
        let path = config.catalog_path.join(name);
        if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
}

fn planted_baseline_id(body: &[u8]) -> String {
    baseline_id(
        "example/model",
        REVISION,
        &[ManifestFile {
            path: "weights.bin".into(),
            sha256: digest(body),
            size_bytes: body.len() as u64,
        }],
    )
    .unwrap()
}

fn plant(volume: &Path, revision: &str, plan: &str, body: &[u8], provenance: Option<&str>) {
    let dir = volume
        .join("preserved")
        .join("example")
        .join("model")
        .join(revision);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("weights.bin"), body).unwrap();
    let mut document = serde_json::json!({
        "schema_version": 1,
        "bundle_id": plan,
        "source": {
            "endpoint": "local",
            "repo_type": "model",
            "repo_id": "example/model",
            "requested_revision": revision,
            "resolved_revision": revision,
            "gated": false,
            "private": false
        },
        "profile": "local-baseline",
        "rights": {"license_id": "unreviewed", "status": "unreviewed"},
        "files": [{
            "path": "weights.bin",
            "size_bytes": body.len(),
            "sha256": digest(body)
        }],
        "excluded": [],
        "dependencies": []
    });
    if let Some(provenance) = provenance {
        document["provenance"] = serde_json::Value::String(provenance.into());
    }
    fs::write(
        dir.join("modelprepper-bundle.json"),
        serde_json::to_vec_pretty(&document).unwrap(),
    )
    .unwrap();
}

#[test]
fn replica_and_rebuild_restore_one_revision_with_the_hub_unreachable() {
    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    let marker: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(config.volumes[0].path.join(".modelprepper-volume.json")).unwrap(),
    )
    .unwrap();
    let copied = replica(&config, &proposal.plan_id, "backup").unwrap();
    assert!(!copied.transfer_authorized);
    assert!(copied.workspace_bytes.is_none());
    assert_eq!(copied.provenance, PROVENANCE_RANGED_HTTPS);
    assert_eq!(copied.failure_domain, "unlabeled");
    assert_eq!(copied.file_count, 5);
    assert!(copied.path.join("model.safetensors").is_file());
    assert_eq!(
        fs::read(copied.path.join("model.safetensors")).unwrap(),
        include_bytes!("../../../examples/readiness/model.safetensors")
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 1);
    let again = replica(&config, &proposal.plan_id, "backup").unwrap();
    assert_eq!(again.path, copied.path);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 1);
    assert_eq!(
        replica(&config, &proposal.plan_id, "primary")
            .err()
            .unwrap()
            .code,
        "replica_same_volume"
    );
    delete_catalog(&config);
    let rebuilt = rebuild(&config).unwrap();
    assert!(!rebuilt.approvals_transferred);
    assert!(!rebuilt.transfer_authorized);
    assert!(rebuilt.workspace_bytes.is_none());
    assert_eq!(rebuilt.vault_id, marker["vault_id"].as_str().unwrap());
    assert_eq!(rebuilt.custody_count, 1);
    assert_eq!(rebuilt.replica_count, 1);
    assert!(rebuilt.conflicts.is_empty());
    assert!(rebuilt.damaged.is_empty());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM proposals"), 0);
    let provenance: String = {
        let catalog = super::super::open_catalog(&config, false).unwrap();
        catalog
            .db
            .query_row("SELECT provenance FROM custody", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(provenance, PROVENANCE_RANGED_HTTPS);
    let shown = crate::vault::status(&config).unwrap();
    assert_eq!(shown.replicas.len(), 1);
    assert_eq!(shown.replicas[0].volume_label, "backup");
}

#[test]
fn a_corrupt_file_and_an_interrupted_replica_are_not_healthy() {
    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    let published = sealed_bundle_file(&config.volumes[0].path, REVISION)
        .parent()
        .unwrap()
        .join("model.safetensors");
    let mut bytes = fs::read(&published).unwrap();
    bytes[0] ^= 0xff;
    fs::write(&published, &bytes).unwrap();
    assert_eq!(
        replica(&config, &proposal.plan_id, "backup")
            .err()
            .unwrap()
            .code,
        "hash_mismatch"
    );
    assert!(
        !config.volumes[1]
            .path
            .join("preserved")
            .join("example")
            .exists()
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);

    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    assert_eq!(
        replica_with(
            &config,
            &proposal.plan_id,
            "backup",
            None,
            Some(ReplicaStop::BeforeRename),
            |_, _| true
        )
        .err()
        .unwrap()
        .code,
        "replica_interrupted"
    );
    assert!(
        !config.volumes[1]
            .path
            .join("preserved")
            .join("example")
            .exists()
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);
    replica(&config, &proposal.plan_id, "backup").unwrap();
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 1);

    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    assert_eq!(
        replica_with(
            &config,
            &proposal.plan_id,
            "backup",
            None,
            Some(ReplicaStop::BeforeCatalog),
            |_, _| true
        )
        .err()
        .unwrap()
        .code,
        "replica_interrupted"
    );
    assert!(sealed_bundle_file(&config.volumes[1].path, REVISION).is_file());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);
    replica(&config, &proposal.plan_id, "backup").unwrap();
    replica(&config, &proposal.plan_id, "backup").unwrap();
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 1);
}

#[test]
fn conflicting_manifests_and_unrecorded_provenance_stay_honest() {
    let (_dir, config, _stage) = setup();
    let plan = digest(b"same-bundle");
    let other = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
    plant(
        &config.volumes[0].path,
        other,
        &plan,
        b"alpha",
        Some(PROVENANCE_RANGED_HTTPS),
    );
    plant(
        &config.volumes[1].path,
        other,
        &plan,
        b"beta",
        Some(PROVENANCE_RANGED_HTTPS),
    );
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.conflicts, vec![plan.clone()]);
    assert_eq!(rebuilt.custody_count, 0);
    assert_eq!(rebuilt.replica_count, 0);
    assert!(
        config.volumes[0]
            .path
            .join("preserved")
            .join("example")
            .join("model")
            .join(other)
            .join("weights.bin")
            .is_file()
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);

    let (_dir, config, _stage) = setup();
    let plan = digest(b"unrecorded");
    let revision = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    plant(&config.volumes[0].path, revision, &plan, b"gamma", None);
    let misplaced = config.volumes[0].path.join("preserved").join("cache");
    fs::create_dir_all(&misplaced).unwrap();
    fs::write(misplaced.join("modelprepper-bundle.json"), b"{}\n").unwrap();
    let rebuilt = rebuild(&config).unwrap();
    assert!(rebuilt.conflicts.is_empty());
    assert_eq!(rebuilt.custody_count, 1);
    assert!(!rebuilt.damaged.is_empty());
    let provenance: String = {
        let catalog = super::super::open_catalog(&config, false).unwrap();
        catalog
            .db
            .query_row("SELECT provenance FROM custody", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(provenance, PROVENANCE_UNRECORDED);
    assert_ne!(provenance, PROVENANCE_RANGED_HTTPS);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM proposals"), 0);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);
}

#[test]
fn import_keeps_local_baseline_provenance_when_bytes_match() {
    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    let outside = stage.parent().unwrap().join("outside");
    let published = sealed_bundle_file(&config.volumes[0].path, REVISION)
        .parent()
        .unwrap()
        .to_path_buf();
    fs::create_dir_all(&outside).unwrap();
    for (name, _, _) in bodies() {
        fs::copy(published.join(name), outside.join(name)).unwrap();
    }
    fs::write(
        outside.join("modelprepper-bundle.json"),
        br#"{"provenance":"upstream-verified (ranged https)"}"#,
    )
    .unwrap();
    let revision = "cccccccccccccccccccccccccccccccccccccccc";
    let imported =
        import_baseline(&config, &outside, "local/baseline", revision, "backup").unwrap();
    assert_eq!(imported.provenance, PROVENANCE_LOCAL_BASELINE);
    assert_eq!(
        imported.consistent_with.as_deref(),
        Some(proposal.plan_id.as_str())
    );
    assert!(!imported.transfer_authorized);
    assert!(imported.workspace_bytes.is_none());
    let bundle: serde_json::Value =
        serde_json::from_slice(&fs::read(imported.path.join("modelprepper-bundle.json")).unwrap())
            .unwrap();
    assert_eq!(bundle["provenance"], PROVENANCE_LOCAL_BASELINE);
    assert_eq!(bundle["source"]["endpoint"], "local");
    let sealed: String = {
        let catalog = super::super::open_catalog(&config, false).unwrap();
        catalog
            .db
            .query_row(
                "SELECT provenance FROM custody WHERE plan_id = ?1",
                [proposal.plan_id.as_str()],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(sealed, PROVENANCE_RANGED_HTTPS);
    assert_eq!(
        count(&config, "SELECT COUNT(*) FROM grants WHERE plan_id != ''"),
        1
    );
    let baseline_grants: i64 = {
        let catalog = super::super::open_catalog(&config, false).unwrap();
        catalog
            .db
            .query_row(
                "SELECT COUNT(*) FROM grants WHERE plan_id = ?1",
                [imported.plan_id.as_str()],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(baseline_grants, 0);
    assert_eq!(
        import_baseline(
            &config,
            &config.volumes[0].path,
            "local/baseline",
            revision,
            "backup"
        )
        .err()
        .unwrap()
        .code,
        "overlapping_vault_paths"
    );
    let empty = stage.parent().unwrap().join("empty");
    fs::create_dir(&empty).unwrap();
    assert_eq!(
        import_baseline(&config, &empty, "local/baseline", revision, "backup")
            .err()
            .unwrap()
            .code,
        "empty_revision"
    );
}

fn failure<T: std::fmt::Debug>(result: crate::Result<T>, expected: &str) {
    match result {
        Ok(value) => panic!("expected {expected}, got {value:?}"),
        Err(error) => assert_eq!(error.code, expected, "{}", error.message),
    }
}

fn bundle_file(volume: &Path, revision: &str) -> PathBuf {
    volume
        .join("preserved")
        .join("example")
        .join("model")
        .join(revision)
        .join("modelprepper-bundle.json")
}

fn sealed_bundle_file(volume: &Path, revision: &str) -> PathBuf {
    let names: Vec<&str> = bodies().into_iter().map(|(name, _, _)| name).collect();
    let selection = super::super::adoption::selection_id("transformers-safetensors-v1", &names);
    super::super::adoption::selection_publish_dir(volume, "example/model", revision, &selection)
        .join("modelprepper-bundle.json")
}

fn rewrite_bundle(path: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let mut document: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    edit(&mut document);
    fs::write(path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
}

fn cell(config: &crate::Config, sql: &str) -> String {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog.db.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn exec(config: &crate::Config, sql: &str, params: impl rusqlite::Params) {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog.db.execute(sql, params).unwrap();
}

#[cfg(unix)]
fn link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn replica_refuses_a_tree_that_is_not_the_sealed_revision() {
    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    let source = sealed_bundle_file(&config.volumes[0].path, REVISION);
    let original = fs::read(&source).unwrap();
    let model = source.parent().unwrap().join("model.safetensors");
    let model_bytes = fs::read(&model).unwrap();

    failure(
        replica(&config, &digest(b"missing-revision"), "backup"),
        "revision_not_sealed",
    );
    failure(
        replica(&config, &proposal.plan_id, "other"),
        "unknown_volume",
    );
    let mut tight = config.clone();
    // Larger than any mounted disk, so the result does not depend on which volume was measured.
    tight.storage.min_free_bytes = 1 << 62;
    failure(
        replica(&tight, &proposal.plan_id, "backup"),
        "insufficient_space",
    );

    for edit in [
        Box::new(|document: &mut serde_json::Value| {
            document["bundle_id"] = serde_json::Value::String(digest(b"other-bundle"));
        }) as Box<dyn Fn(&mut serde_json::Value)>,
        Box::new(|document: &mut serde_json::Value| {
            document["source"]["repo_id"] = serde_json::json!("other/repo");
        }),
        Box::new(|document: &mut serde_json::Value| {
            document["source"]["resolved_revision"] =
                serde_json::json!("dddddddddddddddddddddddddddddddddddddddd");
        }),
        Box::new(|document: &mut serde_json::Value| {
            let first = document["files"][0].clone();
            document["files"] = serde_json::Value::Array(vec![first]);
        }),
        Box::new(|document: &mut serde_json::Value| {
            document["files"][0]["path"] = serde_json::json!("other.bin");
        }),
        Box::new(|document: &mut serde_json::Value| {
            document["files"][0]["sha256"] = serde_json::Value::String(digest(b"different"));
        }),
    ] {
        rewrite_bundle(&source, edit);
        failure(
            replica(&config, &proposal.plan_id, "backup"),
            "destination_conflict",
        );
        fs::write(&source, &original).unwrap();
    }
    assert!(
        !config.volumes[1]
            .path
            .join("preserved")
            .join("example")
            .exists()
    );

    let mut shortened = model_bytes.clone();
    shortened.pop();
    fs::write(&model, &shortened).unwrap();
    failure(
        replica(&config, &proposal.plan_id, "backup"),
        "hash_mismatch",
    );
    fs::remove_file(&model).unwrap();
    fs::create_dir(&model).unwrap();
    failure(
        replica(&config, &proposal.plan_id, "backup"),
        "hash_mismatch",
    );
    fs::remove_dir(&model).unwrap();
    #[cfg(unix)]
    {
        link(model.parent().unwrap().join("LICENSE").as_path(), &model);
        failure(replica(&config, &proposal.plan_id, "backup"), "unsafe_path");
        fs::remove_file(&model).unwrap();
    }
    fs::write(&model, &model_bytes).unwrap();

    let staging = config.volumes[1]
        .path
        .join(".modelprepper-adopt")
        .join(&proposal.plan_id);
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("LICENSE"), b"not-the-license").unwrap();
    fs::write(staging.join("config.partial"), b"stale").unwrap();
    let copied = replica(&config, &proposal.plan_id, "backup").unwrap();
    assert_eq!(fs::read(copied.path.join("LICENSE")).unwrap(), LICENSE);
    assert!(!copied.path.join("config.partial").exists());
    assert!(!copied.transfer_authorized);
    assert!(copied.workspace_bytes.is_none());
    let shown = crate::vault::status(&config).unwrap();
    let status_text = crate::present::render_status(&shown, false, 80);
    assert!(status_text.contains("replica"), "{status_text}");
    assert!(status_text.contains("local list"), "{status_text}");
    let replica_text = crate::present::render_replica(&copied, true, 40);
    assert!(replica_text.contains("replicated"), "{replica_text}");
    assert!(replica_text.contains("unlabeled"), "{replica_text}");

    let dest = copied.path.join("modelprepper-bundle.json");
    let saved = fs::read(&dest).unwrap();
    rewrite_bundle(&dest, |document| {
        document["bundle_id"] = serde_json::Value::String(digest(b"dest-bundle"));
    });
    failure(
        replica(&config, &proposal.plan_id, "backup"),
        "destination_conflict",
    );
    fs::write(&dest, &saved).unwrap();
    rewrite_bundle(&dest, |document| {
        document["files"][0]["sha256"] = serde_json::Value::String(digest(b"dest-sha"));
    });
    failure(
        replica(&config, &proposal.plan_id, "backup"),
        "destination_conflict",
    );
    fs::write(&dest, &saved).unwrap();
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 1);

    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.custody_count, 1);
    assert_eq!(rebuilt.replica_count, 1);
    assert!(rebuilt.conflicts.is_empty());
    let quiet = crate::present::render_rebuild(&rebuilt, false, 80);
    assert!(quiet.contains("none"), "{quiet}");
    assert!(quiet.contains("not transferred"), "{quiet}");
    assert!(!quiet.contains("offline"), "{quiet}");

    let backup = config.volumes[1].path.clone();
    let parked = backup.parent().unwrap().join("backup-unplugged");
    fs::rename(&backup, &parked).unwrap();
    failure(
        replica(&config, &proposal.plan_id, "backup"),
        "volume_unavailable",
    );
    let offline = rebuild(&config).unwrap();
    assert_eq!(offline.offline_volumes, vec!["backup".to_string()]);
    assert_eq!(offline.replica_count, 1);
    let offline_text = crate::present::render_rebuild(&offline, true, 40);
    assert!(offline_text.contains("offline"), "{offline_text}");
    assert!(offline_text.contains("backup"), "{offline_text}");
    fs::rename(&parked, &backup).unwrap();

    exec(
        &config,
        "UPDATE replicas SET manifest = '[]' WHERE volume_label = 'backup'",
        [],
    );
    failure(
        replica(&config, &proposal.plan_id, "backup"),
        "destination_conflict",
    );
    assert_eq!(cell(&config, "SELECT manifest FROM replicas"), "[]");

    let before = cell(&config, "SELECT manifest FROM custody WHERE plan_id != ''");
    let flipped = {
        let mut bytes = model_bytes.clone();
        bytes[0] ^= 0xff;
        bytes
    };
    let flipped_hash = digest(&flipped);
    let flipped_sha512 = {
        use sha2::{Digest, Sha512};
        let bytes = Sha512::digest(&flipped);
        let mut out = String::with_capacity(128);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    };
    for volume in [&config.volumes[0].path, &config.volumes[1].path] {
        let bundle = sealed_bundle_file(volume, REVISION);
        let folder = bundle.parent().unwrap();
        fs::write(folder.join("model.safetensors"), &flipped).unwrap();
        rewrite_bundle(&bundle, |document| {
            let files = document["files"].as_array_mut().unwrap();
            let file = files
                .iter_mut()
                .find(|file| file["path"] == "model.safetensors")
                .unwrap();
            file["sha256"] = serde_json::Value::String(flipped_hash.clone());
        });
    }
    // Rewriting only sha256 without matching sha512 is caught as bundle damage.
    let sha512_caught = rebuild(&config).unwrap();
    assert!(!sha512_caught.damaged.is_empty());
    assert!(sha512_caught.conflicts.is_empty());
    for volume in [&config.volumes[0].path, &config.volumes[1].path] {
        let bundle = sealed_bundle_file(volume, REVISION);
        rewrite_bundle(&bundle, |document| {
            let files = document["files"].as_array_mut().unwrap();
            let file = files
                .iter_mut()
                .find(|file| file["path"] == "model.safetensors")
                .unwrap();
            file["sha512"] = serde_json::Value::String(flipped_sha512.clone());
        });
    }
    let conflicted = rebuild(&config).unwrap();
    assert_eq!(conflicted.conflicts, vec![proposal.plan_id.clone()]);
    assert_eq!(
        cell(&config, "SELECT manifest FROM custody WHERE plan_id != ''"),
        before
    );
    assert_eq!(
        fs::read(
            sealed_bundle_file(&config.volumes[0].path, REVISION)
                .parent()
                .unwrap()
                .join("model.safetensors")
        )
        .unwrap(),
        flipped
    );
}

#[test]
fn import_keeps_a_baseline_only_when_the_tree_and_the_row_agree() {
    let (_dir, config, stage) = setup();
    let outside = stage.parent().unwrap().join("outside");
    fs::create_dir_all(outside.join("notes")).unwrap();
    fs::write(outside.join("weights.bin"), b"baseline-weights").unwrap();
    fs::write(outside.join("notes").join("readme.txt"), b"local note").unwrap();
    let digits = "12".repeat(20);
    let other = "ab".repeat(20);
    let different = "cd".repeat(20);
    failure(
        import_baseline(
            &config,
            Path::new("missing"),
            "local/baseline",
            "main",
            "backup",
        ),
        "invalid_revision",
    );
    let bad_hex = "g".repeat(40);
    failure(
        import_baseline(
            &config,
            Path::new("missing"),
            "local/baseline",
            &bad_hex,
            "backup",
        ),
        "invalid_revision",
    );
    failure(
        import_baseline(&config, &outside, "local/baseline", &digits, "other"),
        "unknown_volume",
    );

    let imported = import_baseline(&config, &outside, "local/baseline", &digits, "backup").unwrap();
    assert!(imported.consistent_with.is_none());
    assert_eq!(imported.provenance, PROVENANCE_LOCAL_BASELINE);
    let again = import_baseline(&config, &outside, "local/baseline", &digits, "backup").unwrap();
    assert_eq!(again.plan_id, imported.plan_id);
    assert_eq!(again.path, imported.path);
    let none_text = crate::present::render_import(&imported, false, 80);
    assert!(none_text.contains("imported"), "{none_text}");
    assert!(!none_text.contains("bytes match"), "{none_text}");

    let matched = import_baseline(&config, &outside, "local/baseline", &other, "primary").unwrap();
    assert_eq!(
        matched.consistent_with.as_deref(),
        Some(imported.plan_id.as_str())
    );
    let match_text = crate::present::render_import(&matched, true, 40);
    assert!(match_text.contains("bytes match"), "{match_text}");
    let elsewhere = stage.parent().unwrap().join("different");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("weights.bin"), b"other-bytes").unwrap();
    let unmatched =
        import_baseline(&config, &elsewhere, "local/baseline", &different, "backup").unwrap();
    assert!(unmatched.consistent_with.is_none());

    let bundle = imported.path.join("modelprepper-bundle.json");
    let saved = fs::read(&bundle).unwrap();
    rewrite_bundle(&bundle, |document| {
        document["provenance"] = serde_json::json!("upstream-verified (ranged https)");
    });
    failure(
        import_baseline(&config, &outside, "local/baseline", &digits, "backup"),
        "destination_conflict",
    );
    fs::write(&bundle, &saved).unwrap();
    rewrite_bundle(&bundle, |document| {
        document["bundle_id"] = serde_json::Value::String(digest(b"not-this-baseline"));
    });
    failure(
        import_baseline(&config, &outside, "local/baseline", &digits, "backup"),
        "destination_conflict",
    );
    fs::write(&bundle, &saved).unwrap();
    rewrite_bundle(&bundle, |document| {
        document["files"][0]["sha256"] = serde_json::Value::String(digest(b"edited"));
    });
    failure(
        import_baseline(&config, &outside, "local/baseline", &digits, "backup"),
        "destination_conflict",
    );
    fs::write(&bundle, &saved).unwrap();
    assert_eq!(
        cell(
            &config,
            "SELECT provenance FROM custody WHERE provenance = 'local-baseline' LIMIT 1",
        ),
        PROVENANCE_LOCAL_BASELINE
    );

    exec(
        &config,
        "UPDATE custody SET provenance = 'rewritten' WHERE plan_id = ?1",
        [imported.plan_id.as_str()],
    );
    failure(
        import_baseline(&config, &outside, "local/baseline", &digits, "backup"),
        "destination_conflict",
    );
    assert_eq!(
        cell(
            &config,
            &format!(
                "SELECT provenance FROM custody WHERE plan_id = '{}'",
                imported.plan_id
            ),
        ),
        "rewritten"
    );
    exec(
        &config,
        "UPDATE custody SET provenance = 'local-baseline', manifest = '[]' WHERE plan_id = ?1",
        [imported.plan_id.as_str()],
    );
    failure(
        import_baseline(&config, &outside, "local/baseline", &digits, "backup"),
        "destination_conflict",
    );
    assert_eq!(
        cell(
            &config,
            &format!(
                "SELECT manifest FROM custody WHERE plan_id = '{}'",
                imported.plan_id
            ),
        ),
        "[]"
    );

    let crowded = stage.parent().unwrap().join("crowded");
    fs::create_dir(&crowded).unwrap();
    for index in 0..1025 {
        fs::write(crowded.join(format!("f{index}.txt")), b"x").unwrap();
    }
    failure(
        import_baseline(&config, &crowded, "local/baseline", &digits, "backup"),
        "too_many_files",
    );

    let blocked = stage.parent().unwrap().join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("weights.bin"), b"x").unwrap();
    let file_dest = config.volumes[1]
        .path
        .join("preserved")
        .join("local")
        .join("baseline")
        .join("ef".repeat(20));
    fs::create_dir_all(file_dest.parent().unwrap()).unwrap();
    fs::write(&file_dest, b"not-a-directory").unwrap();
    failure(
        import_baseline(
            &config,
            &blocked,
            "local/baseline",
            &"ef".repeat(20),
            "backup",
        ),
        "unsafe_path",
    );

    #[cfg(unix)]
    {
        let linked = stage.parent().unwrap().join("linked");
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join("weights.bin"), b"x").unwrap();
        link(&outside, &linked.join("alias"));
        failure(
            import_baseline(&config, &linked, "local/baseline", &digits, "backup"),
            "unsafe_path",
        );
        let odd = stage.parent().unwrap().join("odd");
        fs::create_dir(&odd).unwrap();
        fs::write(odd.join("a\\b"), b"x").unwrap();
        failure(
            import_baseline(&config, &odd, "local/baseline", &digits, "backup"),
            "unsafe_path",
        );
        // APFS rejects a non-UTF-8 name. Linux accepts the byte and import refuses it.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStringExt;
            let raw = stage.parent().unwrap().join("raw");
            fs::create_dir(&raw).unwrap();
            let name = std::ffi::OsString::from_vec(vec![0xff]);
            fs::write(raw.join(name), b"x").unwrap();
            failure(
                import_baseline(&config, &raw, "local/baseline", &digits, "backup"),
                "unsafe_path",
            );
        }
        let piped = stage.parent().unwrap().join("piped");
        fs::create_dir(&piped).unwrap();
        let fifo = piped.join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        failure(
            import_baseline(&config, &piped, "local/baseline", &digits, "backup"),
            "unsafe_path",
        );
        let leaf_revision = "98".repeat(20);
        let leaf = config.volumes[0]
            .path
            .join("preserved")
            .join("local")
            .join("baseline")
            .join(&leaf_revision);
        fs::create_dir_all(leaf.parent().unwrap()).unwrap();
        link(&outside, &leaf);
        failure(
            import_baseline(
                &config,
                &blocked,
                "local/baseline",
                &leaf_revision,
                "primary",
            ),
            "unsafe_vault_path",
        );
    }
}

#[test]
fn rebuild_names_damage_offline_disks_and_marker_loss_without_inventing_rows() {
    let (_dir, config, _stage) = setup();
    let plan = digest(b"placed");
    let revision = "ab".repeat(20);
    plant(
        &config.volumes[0].path,
        &revision,
        &plan,
        b"placed-bytes",
        Some(PROVENANCE_RANGED_HTTPS),
    );
    let preserved = config.volumes[0].path.join("preserved");
    let notes = preserved.join("notes");
    fs::create_dir_all(&notes).unwrap();
    fs::copy(
        preserved
            .join("example")
            .join("model")
            .join(&revision)
            .join("modelprepper-bundle.json"),
        notes.join("modelprepper-bundle.json"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        link(
            &preserved
                .join("example")
                .join("model")
                .join(&revision)
                .join("weights.bin"),
            &preserved.join("alias"),
        );
        assert!(
            std::process::Command::new("mkfifo")
                .arg(preserved.join("pipe"))
                .status()
                .unwrap()
                .success()
        );
        link(&preserved, &config.volumes[1].path.join("preserved"));
    }
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.custody_count, 1);
    assert_eq!(rebuilt.replica_count, 0);
    assert!(rebuilt.conflicts.is_empty());
    assert!(rebuilt.damaged.iter().any(|item| item.contains("notes")));
    assert_eq!(
        cell(&config, "SELECT provenance FROM custody"),
        PROVENANCE_RANGED_HTTPS
    );
    #[cfg(unix)]
    {
        assert!(rebuilt.damaged.iter().any(|item| item.contains("alias")));
        assert!(
            rebuilt
                .damaged
                .iter()
                .any(|item| item.starts_with("backup:") && item.ends_with("preserved"))
        );
        assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);
    }
    let rich = Rebuild {
        schema_version: 1,
        status: "partial",
        vault_id: rebuilt.vault_id.clone(),
        custody_count: 1,
        replica_count: 0,
        damaged: rebuilt.damaged.clone(),
        conflicts: vec![plan.clone()],
        offline_volumes: vec!["backup".into()],
        unconfirmed_copies: Vec::new(),
        unbundled_directories: Vec::new(),
        unknown_upstream_history: Vec::new(),
        approvals_transferred: false,
        transfer_authorized: false,
        workspace_bytes: None,
    };
    let rich_text = crate::present::render_rebuild(&rich, false, 80);
    assert!(rich_text.contains("notes"), "{rich_text}");
    assert!(rich_text.contains(&plan[..12]), "{rich_text}");
    assert!(rich_text.contains("offline"), "{rich_text}");
    let quiet = Rebuild {
        status: "rebuilt",
        damaged: Vec::new(),
        conflicts: Vec::new(),
        offline_volumes: Vec::new(),
        ..rich
    };
    let quiet_text = crate::present::render_rebuild(&quiet, true, 40);
    assert!(quiet_text.contains("none"), "{quiet_text}");
    assert!(!quiet_text.contains("offline"), "{quiet_text}");

    let (_dir, config, _stage) = setup();
    let plan = digest(b"backup-only");
    let revision = "cd".repeat(20);
    plant(
        &config.volumes[1].path,
        &revision,
        &plan,
        b"backup-bytes",
        Some(PROVENANCE_UNRECORDED),
    );
    delete_catalog(&config);
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.custody_count, 1);
    assert_eq!(rebuilt.replica_count, 0);
    assert_eq!(cell(&config, "SELECT volume_label FROM custody"), "backup");
    assert_eq!(
        cell(&config, "SELECT provenance FROM custody"),
        PROVENANCE_UNRECORDED
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);

    let (_dir, config, _stage) = setup();
    delete_catalog(&config);
    let marker = config.volumes[1].path.join(crate::vault::MARKER);
    let original = fs::read(&marker).unwrap();
    fs::remove_file(&marker).unwrap();
    failure(rebuild(&config), "volume_identity_missing");
    assert!(!config.catalog_path.join("catalog.sqlite3").exists());
    let primary: serde_json::Value = serde_json::from_slice(
        &fs::read(config.volumes[0].path.join(crate::vault::MARKER)).unwrap(),
    )
    .unwrap();
    let mut duplicate: serde_json::Value = serde_json::from_slice(&original).unwrap();
    duplicate["volume_id"] = primary["volume_id"].clone();
    fs::write(&marker, serde_json::to_vec(&duplicate).unwrap()).unwrap();
    failure(rebuild(&config), "volume_identity_mismatch");
    assert!(!config.catalog_path.join("catalog.sqlite3").exists());
    fs::write(&marker, original).unwrap();
    assert_eq!(rebuild(&config).unwrap().vault_id, primary["vault_id"]);

    let (_dir, config, _stage) = setup();
    let marker = config.volumes[1].path.join(".modelprepper-volume.json");
    let mut identity: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    identity["label"] = serde_json::json!("other");
    fs::write(&marker, serde_json::to_vec_pretty(&identity).unwrap()).unwrap();
    delete_catalog(&config);
    failure(rebuild(&config), "volume_identity_mismatch");

    let (_dir, config, _stage) = setup();
    let marker = config.volumes[0].path.join(".modelprepper-volume.json");
    let mut identity: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    identity["vault_id"] = serde_json::json!("00000000-0000-4000-8000-000000000001");
    fs::write(&marker, serde_json::to_vec_pretty(&identity).unwrap()).unwrap();
    delete_catalog(&config);
    failure(rebuild(&config), "volume_identity_mismatch");

    let (_dir, config, _stage) = setup();
    fs::write(config.volumes[0].path.join("notes.txt"), b"keep").unwrap();
    delete_catalog(&config);
    failure(rebuild(&config), "directory_not_empty");
    assert_eq!(
        fs::read(config.volumes[0].path.join("notes.txt")).unwrap(),
        b"keep"
    );
}

#[test]
fn one_sealed_plan_is_hashed_and_custody_is_not_rewritten() {
    let (_dir, config, _stage) = setup();
    let plan = "ab".repeat(32);
    let other = "cd".repeat(32);
    let bytes = b"sealed weights";
    let hashed = crate::integrity::hash_exact(
        &bytes[..],
        bytes.len() as u64,
        crate::inventory::HashAlgorithm::Sha256,
        |_| {},
    )
    .unwrap();
    let revision = REVISION;
    let directory = config.volumes[0]
        .path
        .join("preserved")
        .join("example")
        .join("model")
        .join(revision);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("weights.bin"), bytes).unwrap();
    let manifest = format!(
        r#"[{{"path":"weights.bin","sha256":"{}","size_bytes":{}}}]"#,
        hashed.sha256,
        bytes.len()
    );
    let connection =
        rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3")).unwrap();
    connection
        .execute(
            "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/model', ?2, 'upstream-verified (ranged https)', 'primary', ?3, ?4)",
            rusqlite::params![plan, revision, format!("preserved/example/model/{revision}"), manifest],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/other', ?2, 'upstream-verified (ranged https)', 'primary', 'preserved/example/other/rev', '[{\"path\":\"other.bin\",\"sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"size_bytes\":1}]')",
            rusqlite::params![other, revision],
        )
        .unwrap();
    drop(connection);
    let before = count(&config, "SELECT COUNT(*) FROM custody");
    let report = verify_sealed(&config, &plan).unwrap();
    assert_eq!(report.action, "verified");
    assert!(report.matched);
    assert!(!report.vault_mutated);
    assert!(!report.network_contact);
    assert!(report.workspace_bytes.is_none());
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].status, "match");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), before);
    fs::write(directory.join("weights.bin"), b"changed weights").unwrap();
    let mut changed = verify_sealed(&config, &plan).unwrap();
    changed.compare_storage(u64::MAX);
    assert_eq!(changed.storage_fit, "unknown");
    assert!(changed.verified_payload_bytes.is_none());
    assert!(!changed.matched);
    assert_eq!(changed.files[0].status, "mismatch");
    fs::remove_file(directory.join("weights.bin")).unwrap();
    let missing = verify_sealed(&config, &plan).unwrap();
    assert_eq!(missing.files[0].status, "missing");
    assert_eq!(
        verify_sealed(&config, &other).unwrap().files[0].status,
        "missing"
    );
    assert_eq!(
        verify_sealed(&config, "nope").unwrap_err().code,
        "invalid_plan"
    );
    assert_eq!(
        verify_sealed(&config, &"ef".repeat(32)).unwrap_err().code,
        "plan_not_stored"
    );
    let text = crate::present::render_sealed(&report, false, 80);
    assert!(text.contains("matched"), "{text}");
    assert!(text.contains("not a collection custody rehash"), "{text}");
    assert!(
        text.lines().all(|line| line.chars().count() <= 80),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn a_linked_ancestor_is_not_hashed() {
    let (_dir, config, _stage) = setup();
    let plan = "ab".repeat(32);
    let outside_dir = config.volumes[0].path.join("outside");
    fs::create_dir(&outside_dir).unwrap();
    let bytes = b"outside weights";
    fs::write(outside_dir.join("weights.bin"), bytes).unwrap();
    let hashed = crate::integrity::hash_exact(
        &bytes[..],
        bytes.len() as u64,
        crate::inventory::HashAlgorithm::Sha256,
        |_| {},
    )
    .unwrap();
    let directory = config.volumes[0]
        .path
        .join("preserved")
        .join("example")
        .join("model")
        .join(REVISION);
    fs::create_dir_all(&directory).unwrap();
    link(&outside_dir, &directory.join("nested"));
    let manifest = format!(
        r#"[{{"path":"nested/weights.bin","sha256":"{}","size_bytes":{}}}]"#,
        hashed.sha256,
        bytes.len()
    );
    let connection =
        rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3")).unwrap();
    connection
        .execute(
            "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/model', ?2, 'upstream-verified (ranged https)', 'primary', 'preserved/example/model/rev', ?3)",
            rusqlite::params![plan, REVISION, manifest],
        )
        .unwrap();
    drop(connection);
    let report = verify_sealed(&config, &plan).unwrap();
    assert!(!report.matched);
    assert_eq!(report.files[0].status, "mismatch");
    assert_eq!(fs::read(outside_dir.join("weights.bin")).unwrap(), bytes);
}

#[test]
fn partial_is_a_valid_payload_extension_and_recorded_retries_need_no_second_copy() {
    let (_dir, mut config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    for (name, bytes) in [("model.partial", "first"), ("model.txt", "second")] {
        fs::write(incoming.join(name), bytes).unwrap();
    }
    let import =
        import_baseline(&config, &incoming, "example/intake", REVISION, "primary").unwrap();
    let staging = config.volumes[1]
        .path
        .join(".modelprepper-adopt")
        .join(&import.plan_id);
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("model.partial"), b"first").unwrap();
    fs::write(staging.join("model.txt"), b"broken").unwrap(); // Same length as the correct bytes.
    fs::write(staging.join("old.partial"), b"obsolete scratch").unwrap();
    fs::write(staging.join(BUNDLE_NAME), b"interrupted bundle").unwrap();
    let reserve = config.storage.min_free_bytes;
    config.storage.min_free_bytes = u64::MAX - 1024;
    failure(
        replica(&config, &import.plan_id, "backup"),
        "insufficient_space",
    );
    assert_eq!(fs::read(staging.join("model.partial")).unwrap(), b"first");
    assert!(!staging.join("old.partial").exists() && !staging.join("model.txt").exists());
    assert!(!staging.join(BUNDLE_NAME).exists());
    assert_eq!(fs::read(import.path.join("model.txt")).unwrap(), b"second");
    assert!(status(&config).unwrap().replicas.is_empty());
    config.storage.min_free_bytes = reserve;
    let replica = replica(&config, &import.plan_id, "backup").unwrap();
    assert_eq!(
        fs::read(replica.path.join("model.partial")).unwrap(),
        b"first"
    );
    config.storage.min_free_bytes = u64::MAX - 1024;
    import_baseline(&config, &incoming, "example/intake", REVISION, "primary").unwrap();
    super::replica(&config, &import.plan_id, "backup").unwrap();
}

#[test]
fn identical_bytes_do_not_merge_conflicting_custody_evidence() {
    let (_dir, config, _stage) = setup();
    let plan = planted_baseline_id(b"same");
    for volume in &config.volumes {
        plant(
            &volume.path,
            REVISION,
            &plan,
            b"same",
            Some(PROVENANCE_LOCAL_BASELINE),
        );
    }
    let secondary = bundle_file(&config.volumes[1].path, REVISION);
    rewrite_bundle(&secondary, |doc| {
        doc["provenance"] = PROVENANCE_RANGED_HTTPS.into()
    });
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.conflicts, vec![plan.clone()]);
    assert_eq!((rebuilt.custody_count, rebuilt.replica_count), (0, 0));
    rewrite_bundle(&secondary, |doc| {
        doc["provenance"] = PROVENANCE_LOCAL_BASELINE.into()
    });
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!((rebuilt.custody_count, rebuilt.replica_count), (1, 1));
    rewrite_bundle(&secondary, |doc| {
        doc["provenance"] = PROVENANCE_RANGED_HTTPS.into()
    });
    failure(replica(&config, &plan, "backup"), "destination_conflict");
}

#[test]
fn partial_rebuild_keeps_good_bundles_and_accounts_for_an_unconfirmed_copy() {
    let (dir, config, _) = setup();
    let plan = planted_baseline_id(b"model");
    for volume in &config.volumes {
        plant(
            &volume.path,
            REVISION,
            &plan,
            b"model",
            Some(PROVENANCE_LOCAL_BASELINE),
        );
    }
    let complete = rebuild(&config).unwrap();
    assert_eq!(complete.status, "rebuilt");
    let document = bundle_file(&config.volumes[1].path, REVISION);
    let held = dir.path().join("held-document");
    fs::rename(&document, &held).unwrap();
    let partial = rebuild(&config).unwrap();
    assert_eq!(partial.status, "partial");
    assert_eq!(partial.unconfirmed_copies, [format!("backup:{plan}")]);
    assert_eq!(partial.unbundled_directories.len(), 1);
    assert_eq!((partial.custody_count, partial.replica_count), (1, 1));
    // An entirely absent revision is known only to the old catalog.
    let tree = document.parent().unwrap();
    let detached = dir.path().join("detached-tree");
    fs::rename(tree, &detached).unwrap();
    let missing = rebuild(&config).unwrap();
    assert_eq!(missing.unconfirmed_copies, partial.unconfirmed_copies);
    assert!(missing.unbundled_directories.is_empty());
    fs::rename(&detached, tree).unwrap();
    delete_catalog(&config);
    let fresh = rebuild(&config).unwrap();
    assert_eq!(fresh.status, "partial");
    assert_eq!(fresh.unbundled_directories, partial.unbundled_directories);
    assert!(fresh.unconfirmed_copies.is_empty());
    assert_eq!((fresh.custody_count, fresh.replica_count), (1, 0));
    fs::rename(&held, &document).unwrap();
    let repaired = rebuild(&config).unwrap();
    assert_eq!(repaired.status, "rebuilt");
    assert_eq!((repaired.custody_count, repaired.replica_count), (1, 1));
    assert!(repaired.unbundled_directories.is_empty() && repaired.unconfirmed_copies.is_empty());
}

#[test]
fn bundle_name_in_a_repo_id_or_nested_payload_rebuilds_cleanly() {
    let (_dir, config, stage) = setup();
    let source = stage.parent().unwrap().join("source");
    fs::create_dir_all(source.join("assets")).unwrap();
    fs::write(source.join("assets").join(BUNDLE_NAME), b"ordinary payload").unwrap();
    let original = import_baseline(
        &config,
        &source,
        "local/modelprepper-bundle.json",
        REVISION,
        "primary",
    )
    .unwrap();
    delete_catalog(&config);
    let report = rebuild(&config).unwrap();
    assert_eq!(report.status, "rebuilt");
    assert_eq!(report.custody_count, 1);
    assert!(verify_sealed(&config, &original.plan_id).unwrap().matched);
}

#[test]
fn baseline_refuses_root_manifest_aliases_before_copying_payload() {
    let (_dir, config, stage) = setup();
    let source = stage.parent().unwrap().join("incoming");
    fs::create_dir(&source).unwrap();
    let alias = source.join("ModelPrepper-Bundle.JSON");
    fs::write(&alias, b"keep").unwrap();
    let import = || import_baseline(&config, &source, "local/example", REVISION, "primary");
    failure(import(), "destination_conflict");
    assert_eq!(fs::read(&alias).unwrap(), b"keep");
    fs::remove_file(&alias).unwrap();
    fs::create_dir(&alias).unwrap();
    fs::write(alias.join("shard"), b"payload").unwrap();
    failure(import(), "destination_conflict");
    assert_eq!(fs::read(alias.join("shard")).unwrap(), b"payload");
    assert!(!config.volumes[0].path.join(".modelprepper-adopt").exists());
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn recovering_from_only_the_backup_needs_no_original_catalog_or_primary() {
    let (dir, config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("weights.bin"), b"tiny local baseline").unwrap();
    let original =
        import_baseline(&config, &incoming, "local/example", REVISION, "primary").unwrap();
    replica(&config, &original.plan_id, "backup").unwrap();
    fs::rename(&config.catalog_path, dir.path().join("unavailable-catalog")).unwrap();
    fs::rename(
        &config.volumes[0].path,
        dir.path().join("unavailable-primary"),
    )
    .unwrap();

    let mut recovery = config.clone();
    recovery.catalog_path = fs::canonicalize(dir.path())
        .unwrap()
        .join("recovery-catalog");
    recovery.volumes.retain(|volume| volume.label == "backup");
    recovery.storage.default_volume = "backup".into();
    let result = rebuild(&recovery).unwrap();
    assert_eq!((result.custody_count, result.replica_count), (1, 0));
    assert!(result.damaged.is_empty() && result.conflicts.is_empty());
    let checked = verify_sealed(&recovery, &original.plan_id).unwrap();
    assert!(checked.matched);
    assert_eq!(
        cell(&recovery, "SELECT provenance FROM custody"),
        PROVENANCE_LOCAL_BASELINE
    );
    assert_eq!(count(&recovery, "SELECT COUNT(*) FROM grants"), 0);
    assert!(!config.catalog_path.exists() && !config.volumes[0].path.exists());
}

#[test]
fn staging_requires_the_disk_that_was_present_before_hashing() {
    let (dir, config, _) = setup();
    let observed = status(&config).unwrap();
    let volume = mounted(&observed, "backup").unwrap();
    let detached = dir.path().join("detached");
    fs::rename(&volume.path, &detached).unwrap();
    fs::create_dir(&volume.path).unwrap();
    let staging = volume.path.join(".modelprepper-adopt").join("test");
    for replacement_marker in [false, true] {
        if replacement_marker {
            fs::copy(
                config.volumes[0].path.join(crate::vault::MARKER),
                volume.path.join(crate::vault::MARKER),
            )
            .unwrap();
        }
        let disks = CopyDisks {
            source: None,
            destination: volume,
            vault_id: &observed.vault_id,
        };
        let error = stage_payload_files(dir.path(), &staging, &[], b"", &disks, 0, &mut || Ok(()))
            .unwrap_err();
        assert_eq!(error.code, "volume_unavailable");
        assert!(!staging.parent().unwrap().exists());
    }
    assert!(status(&config).unwrap().replicas.is_empty());
}

#[test]
fn backup_verification_uses_the_recorded_copy_even_with_a_missing_primary() {
    let (dir, config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("part.bin"), b"first").unwrap();
    let primary = import_baseline(&config, &incoming, "local/demo", REVISION, "primary").unwrap();
    let check = |volume| verify_sealed_on_volume(&config, &primary.plan_id, Some(volume));
    assert_eq!(check("unknown").unwrap_err().code, "unknown_volume");
    assert_eq!(check("backup").unwrap_err().code, "replica_not_recorded");
    // Independently importing the same baseline on another volume used to leave it uncataloged.
    let backup = import_baseline(&config, &incoming, "local/demo", REVISION, "backup").unwrap();
    import_baseline(&config, &incoming, "local/demo", REVISION, "backup").unwrap();
    let listed = status(&config).unwrap();
    assert_eq!(listed.replicas.len(), 1);
    assert_eq!(listed.replicas[0].plan_id, listed.preserved[0].plan_id);
    fs::rename(&config.volumes[0].path, dir.path().join("unavailable")).unwrap();
    let report = check("backup").unwrap();
    assert!(report.matched);
    assert_eq!(
        (report.volume_label.as_str(), report.copy_kind),
        ("backup", "replica")
    );
    assert_eq!(
        verify_sealed(&config, &primary.plan_id).unwrap().action,
        "offline"
    );
    fs::write(backup.path.join("part.bin"), b"other").unwrap();
    assert_eq!(check("backup").unwrap().files[0].status, "mismatch");
    fs::remove_file(backup.path.join(BUNDLE_NAME)).unwrap();
    assert!(check("backup").is_err());
    fs::remove_file(config.volumes[1].path.join(crate::vault::MARKER)).unwrap();
    let absent = check("backup").unwrap();
    assert_eq!(absent.volume_state, "identity_missing");
    assert!(!absent.matched && absent.files.is_empty());
}

#[test]
fn rebuild_recovers_the_backup_when_the_primary_preserved_root_is_damaged() {
    let (dir, config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("weights.bin"), b"retained").unwrap();
    let saved = import_baseline(&config, &incoming, "example/model", REVISION, "primary").unwrap();
    replica(&config, &saved.plan_id, "backup").unwrap();
    let preserved = config.volumes[0].path.join("preserved");
    let held = dir.path().join("held");
    fs::rename(&preserved, &held).unwrap();
    fs::write(&preserved, b"unrelated file").unwrap();
    delete_catalog(&config);

    let report = rebuild(&config).unwrap();
    assert_eq!(report.status, "partial");
    assert_eq!(report.damaged.len(), 1);
    assert!(report.damaged[0].starts_with("primary:"));
    assert_eq!((report.custody_count, report.replica_count), (1, 0));
    assert!(verify_sealed(&config, &saved.plan_id).unwrap().matched);
    assert_eq!(fs::read(&preserved).unwrap(), b"unrelated file");

    fs::remove_file(&preserved).unwrap();
    fs::rename(&held, &preserved).unwrap();
    let retry = rebuild(&config).unwrap();
    assert_eq!(retry.status, "rebuilt");
    assert_eq!((retry.custody_count, retry.replica_count), (1, 1));
}

#[test]
fn rebuild_rejects_a_stale_baseline_id_after_catalog_loss() {
    let (_dir, config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("weights.bin"), b"original").unwrap();
    let saved = import_baseline(&config, &incoming, "example/model", REVISION, "primary").unwrap();
    let backup = replica(&config, &saved.plan_id, "backup").unwrap();
    let manifest = saved.path.join(BUNDLE_NAME);
    fs::write(saved.path.join("weights.bin"), b"modified").unwrap();
    rewrite_bundle(&manifest, |doc| {
        doc["files"][0]["sha256"] = digest(b"modified").into()
    });
    delete_catalog(&config);

    let report = rebuild(&config).unwrap();
    assert_eq!(report.status, "partial");
    assert_eq!(
        report.damaged,
        [format!(
            "primary:{}",
            manifest.canonicalize().unwrap().display()
        )]
    );
    assert!(report.conflicts.is_empty());
    assert_eq!((report.custody_count, report.replica_count), (1, 0));
    let verified = verify_sealed(&config, &saved.plan_id).unwrap();
    assert!(verified.matched);
    assert_eq!(verified.volume_label, "backup");
    assert_eq!(
        fs::read(backup.path.join("weights.bin")).unwrap(),
        b"original"
    );
}

#[cfg(unix)]
#[test]
fn rebuild_keeps_a_readable_sibling_of_an_unreadable_directory() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("weights.bin"), b"intact").unwrap();
    let saved = import_baseline(&config, &incoming, "example/model", REVISION, "primary").unwrap();
    let unreadable = config.volumes[0].path.join("preserved/example/other");
    fs::create_dir(&unreadable).unwrap();
    let original = fs::metadata(&unreadable).unwrap().permissions();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    // A privileged runner can still enumerate a mode-000 directory.
    let denied = fs::read_dir(&unreadable).is_err();
    delete_catalog(&config);
    let result = rebuild(&config);
    fs::set_permissions(&unreadable, original).unwrap();
    let report = result.unwrap();
    if denied {
        assert_eq!(report.status, "partial");
        assert_eq!(
            report.damaged,
            [format!("primary:{}", unreadable.display())]
        );
    } else {
        assert_eq!(report.status, "rebuilt");
    }
    assert_eq!((report.custody_count, report.replica_count), (1, 0));
    assert!(verify_sealed(&config, &saved.plan_id).unwrap().matched);
}

#[test]
fn round2_hardening_blocks_provenance_forgery_unsafe_paths_and_handles_legacy_sha512() {
    let (_dir, config, stage) = setup();

    // 1. Smuggling <16-hex>/modelprepper-bundle.json inside a local-baseline import is refused.
    let incoming = stage.parent().unwrap().join("smuggle");
    let nested_sel = incoming.join("0123456789abcdef");
    fs::create_dir_all(&nested_sel).unwrap();
    fs::write(incoming.join("weights.bin"), b"payload").unwrap();
    fs::write(nested_sel.join(BUNDLE_NAME), b"{}").unwrap();
    failure(
        import_baseline(&config, &incoming, "local/smuggle", REVISION, "primary"),
        "destination_conflict",
    );

    // 2. A legitimate 16-hex payload subdirectory inside a direct baseline does NOT trigger a
    // false-positive unbundled_directories finding on rebuild, while an actual unbundled selection
    // root under a revision directory without a direct bundle IS reported.
    fs::remove_file(nested_sel.join(BUNDLE_NAME)).unwrap();
    fs::write(nested_sel.join("shard.bin"), b"shard").unwrap();
    let imported =
        import_baseline(&config, &incoming, "local/smuggle", REVISION, "primary").unwrap();
    let orphan_sel = config.volumes[0]
        .path
        .join("preserved/local/orphan")
        .join(REVISION)
        .join("fedcba9876543210");
    fs::create_dir_all(&orphan_sel).unwrap();
    fs::write(orphan_sel.join("part.bin"), b"orphan").unwrap();
    delete_catalog(&config);
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.custody_count, 1);
    assert!(
        rebuilt
            .unbundled_directories
            .iter()
            .any(|entry| entry.contains("fedcba9876543210")),
        "{:?}",
        rebuilt.unbundled_directories
    );
    assert!(
        !rebuilt
            .unbundled_directories
            .iter()
            .any(|entry| entry.contains("smuggle")),
        "{:?}",
        rebuilt.unbundled_directories
    );
    assert!(verify_sealed(&config, &imported.plan_id).unwrap().matched);
    fs::remove_dir_all(config.volumes[0].path.join("preserved/local/orphan")).unwrap();

    // 3. bundle_bytes_compatible handles symmetric legacy sha512 omission and rejects metadata drift.
    let with_sha512 = serde_json::json!({
        "schema_version": 1,
        "bundle_id": "a".repeat(64),
        "rights": {"license_id": "mit", "status": "matched"},
        "files": [{"path": "w.bin", "size_bytes": 1, "sha256": "b".repeat(64), "sha512": "c".repeat(128)}]
    });
    let without_sha512 = serde_json::json!({
        "schema_version": 1,
        "bundle_id": "a".repeat(64),
        "rights": {"license_id": "mit", "status": "matched"},
        "files": [{"path": "w.bin", "size_bytes": 1, "sha256": "b".repeat(64)}]
    });
    let wrong_rights = serde_json::json!({
        "schema_version": 1,
        "bundle_id": "a".repeat(64),
        "rights": {"license_id": "apache-2.0", "status": "matched"},
        "files": [{"path": "w.bin", "size_bytes": 1, "sha256": "b".repeat(64)}]
    });
    let a = serde_json::to_vec(&with_sha512).unwrap();
    let b = serde_json::to_vec(&without_sha512).unwrap();
    let c = serde_json::to_vec(&wrong_rights).unwrap();
    assert!(bundle_bytes_compatible(&a, &b));
    assert!(bundle_bytes_compatible(&b, &a));
    assert!(!bundle_bytes_compatible(&a, &c));
    assert!(!bundle_bytes_compatible(b"not json", &a));

    // 4. parse_published_bundle rejects Windows drive-prefix paths and reserved names.
    for bad_path in ["C:/Windows/win.ini", "CON", "NUL", "a/../b"] {
        let doc = serde_json::json!({
            "schema_version": 1,
            "bundle_id": "a".repeat(64),
            "source": {
                "endpoint": "https://huggingface.co",
                "repo_type": "model",
                "repo_id": "example/model",
                "requested_revision": "main",
                "resolved_revision": REVISION,
            },
            "profile": "publisher-safetensors-v1",
            "rights": {"license_id": "mit", "status": "matched"},
            "files": [{"path": bad_path, "size_bytes": 1, "sha256": "b".repeat(64)}],
            "excluded": [],
            "dependencies": [],
            "provenance": PROVENANCE_LOCAL_BASELINE,
        });
        assert!(
            seal::parse_published_bundle(&serde_json::to_vec(&doc).unwrap()).is_err(),
            "bad path {bad_path} must be rejected"
        );
    }
}

/// A recovery bundle for a local adoption lists terms files beside the matched
/// verdict, names the code-free tokenizer, and leaves repository code out.
#[test]
fn an_adoption_recovery_bundle_keeps_terms_and_the_tokenizer_directory() {
    const TERMS: &[u8] = b"Use this model lawfully.\n";
    const COMPAT: &[u8] = br#"{"tokenizer_class":"PreTrainedTokenizerFast"}"#;
    let tokenizer = include_bytes!("../../../examples/readiness/tokenizer.json").as_slice();
    let kept: Vec<(&str, &[u8], Role)> = vec![
        ("LICENSE", LICENSE, Role::License),
        ("USAGE_POLICY", TERMS, Role::Policy),
        (
            "config.json",
            include_bytes!("../../../examples/readiness/config.json"),
            Role::Config,
        ),
        (
            "model.safetensors",
            include_bytes!("../../../examples/readiness/model.safetensors"),
            Role::Weight,
        ),
        (
            "tokenizer-compat/tokenizer.json",
            tokenizer,
            Role::Tokenizer,
        ),
        (
            "tokenizer-compat/tokenizer_config.json",
            COMPAT,
            Role::Tokenizer,
        ),
    ];
    let entry = |path: &str, bytes: &[u8], role, required| SourceFile {
        path: path.into(),
        size_bytes: bytes.len() as u64,
        upstream_hash: Some(UpstreamHash {
            algorithm: HashAlgorithm::Sha256,
            value: digest(bytes),
        }),
        role,
        required,
    };
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("tokenizer-compat")).unwrap();
    let mut files = Vec::new();
    let mut recorded = Vec::new();
    for (path, bytes, role) in &kept {
        fs::write(root.path().join(path), bytes).unwrap();
        files.push(entry(path, bytes, *role, true));
        recorded.push(ManifestFile {
            path: (*path).into(),
            sha256: digest(bytes),
            size_bytes: bytes.len() as u64,
        });
    }
    files.push(entry(
        "tokenization_fixture.py",
        b"import os\n",
        Role::RepositoryCode,
        false,
    ));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    recorded.sort_by(|a, b| a.path.cmp(&b.path));
    let mut inventory = inventory();
    inventory.files = files;
    inventory.tokenizer_directory = Some("tokenizer-compat".into());
    let evidence = |path: &str, bytes: &[u8]| CapturedEvidence {
        path: path.into(),
        sha256: digest(bytes),
        text: String::from_utf8(bytes.to_vec()).unwrap(),
    };
    let proposal = crate::vault::Proposal {
        schema_version: 1,
        plan_id: "a".repeat(64),
        decision: crate::vault::Decision::Approved,
        created_at: 0,
        observed_available_bytes: 1,
        decided_at: None,
        policy_current: true,
        transfer_authorized: false,
        review: crate::vault::SourceReview {
            schema_version: 1,
            domain: "modelprepper.source-review.v1".into(),
            vault_id: "vault".into(),
            volume_id: "volume".into(),
            volume_label: "primary".into(),
            policy_digest: "abc".into(),
            inventory,
            evidence: vec![
                evidence("LICENSE", LICENSE),
                evidence("USAGE_POLICY", TERMS),
            ],
            terms_not_captured: Vec::new(),
            selected_files: Vec::new(),
            excluded_files: Vec::new(),
            payload_bytes: 0,
            min_free_bytes: 1,
            workspace_bytes: None,
            blockers: Vec::new(),
            files_profile: None,
            selection: Vec::new(),
        },
    };
    let row = CustodyRow {
        plan_id: "a".repeat(64),
        repo: "example/model".into(),
        revision: REVISION.into(),
        provenance: adoption::PROVENANCE_LOCAL_UPSTREAM.into(),
        volume_label: "primary".into(),
        relative: String::new(),
        manifest: String::new(),
    };
    let (bytes, _) =
        adoption_recovery_bundle(&proposal, &row, root.path(), &recorded, &mut || Ok(())).unwrap();
    let bundle: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(bundle["rights"]["status"], "matched");
    assert_eq!(
        bundle["rights"]["policy_paths"],
        serde_json::json!(["USAGE_POLICY"])
    );
    assert_eq!(bundle["tokenizer_directory"], "tokenizer-compat");
    assert_eq!(
        bundle["excluded"],
        serde_json::json!(["tokenization_fixture.py"])
    );
    assert_eq!(bundle["files"].as_array().unwrap().len(), kept.len());
}

#[test]
fn replica_requires_confirmed_identities_and_both_markers() {
    let (_dir, config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("model.bin"), b"abc").unwrap();
    let saved = import_baseline(&config, &incoming, "example/intake", REVISION, "primary").unwrap();
    let current = status(&config).unwrap();
    let source = mounted(&current, "primary").unwrap();
    let destination = mounted(&current, "backup").unwrap();
    let expected = ReplicaExpectation {
        vault_id: &current.vault_id,
        source_volume_id: &source.volume_id,
        destination_volume_id: &destination.volume_id,
    };
    let copy = |ids| replica_for(&config, &saved.plan_id, "backup", ids);
    for stale in [
        ReplicaExpectation {
            vault_id: "old",
            ..expected
        },
        ReplicaExpectation {
            source_volume_id: "old",
            ..expected
        },
        ReplicaExpectation {
            destination_volume_id: "old",
            ..expected
        },
    ] {
        failure(copy(stale), "replica_changed");
    }
    let disks = CopyDisks {
        vault_id: &current.vault_id,
        source: Some(source),
        destination,
    };
    for (disk, other) in [(source, destination), (destination, source)] {
        let marker = disk.path.join(crate::vault::MARKER);
        let original = fs::read(&marker).unwrap();
        fs::remove_file(&marker).unwrap();
        failure(disks.check(), "volume_unavailable");
        failure(copy(expected), "volume_unavailable");
        fs::copy(other.path.join(crate::vault::MARKER), &marker).unwrap();
        failure(disks.check(), "volume_unavailable");
        failure(copy(expected), "volume_unavailable");
        fs::write(&marker, original).unwrap();
    }
    assert!(!destination.path.join(".modelprepper-adopt").exists());
    assert!(!destination.path.join("preserved").exists());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);
    copy(expected).unwrap();
    failure(
        copy(ReplicaExpectation {
            destination_volume_id: "old",
            ..expected
        }),
        "replica_changed",
    );
}

#[test]
fn replica_accepts_read_only_source_but_needs_writable_destination() {
    let (_dir, config, _) = setup();
    let mut current = status(&config).unwrap();
    for volume in &mut current.volumes {
        volume.read_only = volume.label == "primary";
    }
    let source = mounted(&current, "primary").unwrap();
    let destination = mounted(&current, "backup").unwrap();
    let disks = CopyDisks {
        vault_id: &current.vault_id,
        source: Some(source),
        destination,
    };
    disks.check().unwrap();
    failure(
        CopyDisks {
            vault_id: &current.vault_id,
            source: Some(destination),
            destination: source,
        }
        .check(),
        "filesystem_read_only",
    );
}

#[test]
fn reserve_accounts_for_the_manifest_even_for_a_complete_stage() {
    copy_space(30, 10, 8, 12).unwrap();
    failure(copy_space(29, 10, 8, 12), "insufficient_space");
    failure(copy_space(7, 0, 8, 0), "insufficient_space");
}

#[test]
fn copies_share_a_volume_limit_but_published_retries_remain_recoverable() {
    let (_dir, mut config, stage) = setup();
    let incoming = stage.parent().unwrap().join("incoming");
    fs::create_dir(&incoming).unwrap();
    fs::write(incoming.join("model.bin"), b"abc").unwrap();
    let saved = import_baseline(&config, &incoming, "example/intake", REVISION, "primary").unwrap();
    fs::write(incoming.join("model.bin"), b"abcd").unwrap();
    let backup = |config: &crate::Config, repo: &str| {
        import_baseline(config, &incoming, repo, REVISION, "backup")
    };
    backup(&config, "example/second").unwrap();
    config.storage.max_stored_bytes = 6;
    failure(
        replica(&config, &saved.plan_id, "backup"),
        "storage_ceiling_reached",
    );
    config.storage.max_stored_bytes = 7;
    replica(&config, &saved.plan_id, "backup").unwrap();
    assert_eq!(crate::vault::stored_bytes(&config).unwrap(), 3);
    config.storage.default_volume = "backup".to_owned();
    assert_eq!(crate::vault::stored_bytes(&config).unwrap(), 7);
    failure(backup(&config, "example/third"), "storage_ceiling_reached");
    config.storage.max_stored_bytes = 1;
    replica(&config, &saved.plan_id, "backup").unwrap();
    backup(&config, "example/second").unwrap();
    exec(&config, "UPDATE replicas SET manifest='[{}]'", []);
    failure(crate::vault::stored_bytes(&config), "catalog_failed");
}

#[test]
fn lost_publisher_history_is_unknown_even_when_both_bundles_verify() {
    use crate::vault::{open_catalog, upstream};
    for scenario in ["open", "cleared", "no event"] {
        let (_dir, config, stage) = setup();
        let proposal = seal_requested(&config, &stage, REVISION);
        let plan = &proposal.plan_id;
        let repo = "example/model";
        assert_eq!(
            proposal.review.inventory.source.requested_revision,
            REVISION
        );
        let second = replica(&config, plan, "backup").unwrap();
        {
            let catalog = open_catalog(&config, false).unwrap();
            if scenario != "no event" {
                upstream::record(
                    &catalog,
                    repo,
                    REVISION,
                    "revision_missing",
                    "fixture",
                    1_700_000_000,
                )
                .unwrap();
            }
            if scenario == "cleared" {
                upstream::clear(&catalog, repo, REVISION, 1_700_000_060).unwrap();
            }
        }
        let before = status(&config).unwrap();
        assert_eq!(before.upstream.len(), usize::from(scenario != "no event"));
        if let Some(event) = before.upstream.first() {
            assert_eq!(event.requested_revision, REVISION);
            assert_eq!(event.first_seen, "2023-11-14T22:13:20Z");
            assert_eq!(event.open, scenario == "open");
            assert_eq!(event.cleared_at.is_some(), scenario == "cleared");
        }
        assert!(
            rebuild(&config)
                .unwrap()
                .unknown_upstream_history
                .is_empty()
        );
        assert_eq!(status(&config).unwrap().upstream, before.upstream);
        let bundle = fs::read(second.path.join(BUNDLE_NAME)).unwrap();
        delete_catalog(&config);
        let rebuilt = rebuild(&config).unwrap();
        assert_eq!(rebuilt.status, "rebuilt");
        assert_eq!((rebuilt.custody_count, rebuilt.replica_count), (1, 1));
        assert!(!rebuilt.approvals_transferred && !rebuilt.transfer_authorized);
        assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);
        assert_eq!(rebuilt.unknown_upstream_history, [repo]);
        assert_eq!(crate::vault::brief(&config).unwrap().history_gaps, 1);
        assert!(
            crate::present::render_rebuild(&rebuilt, false, 90).contains("unknown after recovery")
        );
        for volume in ["primary", "backup"] {
            let checked = verify_sealed_on_volume(&config, plan, Some(volume)).unwrap();
            assert!(checked.matched && checked.files.len() == files().len());
            for (name, body, _) in bodies() {
                let root = config.volumes.iter().find(|v| v.label == volume).unwrap();
                let relative = second.path.strip_prefix(&config.volumes[1].path).unwrap();
                assert_eq!(
                    digest(&fs::read(root.path.join(relative).join(name)).unwrap()),
                    digest(body)
                );
            }
        }
        let now = status(&config).unwrap();
        assert!(now.upstream.is_empty());
        assert_eq!(now.unknown_upstream_history, [repo]);
        assert!(crate::present::render_status(&now, false, 90).contains("unknown after recovery"));
        crate::collection::store(&config, include_str!("../../../examples/collection.toml"))
            .unwrap();
        let report = crate::collection::custody(&config, "offline coding").unwrap();
        assert!(!report.entries[0].retired);
        assert!(
            report.entries[0]
                .blocks
                .contains(&"upstream history unknown after recovery")
        );
        assert!(
            !report.entries[1]
                .blocks
                .contains(&"upstream history unknown after recovery")
        );
        {
            let catalog = open_catalog(&config, false).unwrap();
            upstream::record(
                &catalog,
                repo,
                REVISION,
                "revision_missing",
                "later",
                1_700_000_120,
            )
            .unwrap();
            upstream::clear(&catalog, repo, REVISION, 1_700_000_180).unwrap();
        }
        let later = crate::collection::custody(&config, "offline coding").unwrap();
        assert!(
            later.entries[0]
                .blocks
                .contains(&"upstream was unavailable")
        );
        assert!(
            later.entries[0]
                .blocks
                .contains(&"upstream history unknown after recovery")
        );
        assert_eq!(rebuild(&config).unwrap().unknown_upstream_history, [repo]);
        assert_eq!(fs::read(second.path.join(BUNDLE_NAME)).unwrap(), bundle);
    }
}

#[test]
fn missing_catalog_preview_is_read_only_and_rechecks_settings_disks_and_database() {
    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    let original = status(&config).unwrap();
    assert_eq!(
        preview_recovery(&config).err().unwrap().code,
        "catalog_exists"
    );
    delete_catalog(&config);
    let db = config.catalog_path.join("catalog.sqlite3");
    let shown = preview_recovery(&config).unwrap();
    assert_eq!(shown.vault_id(), original.vault_id);
    assert_eq!(shown.volumes_with_ids().count(), 2);
    assert_eq!(shown.catalog_path(), config.catalog_path);
    assert!(!db.exists());
    let mut changed = config.clone();
    changed.storage.min_free_bytes += 1;
    assert_eq!(
        recover_missing(&changed, &shown).unwrap_err().code,
        "recovery_changed"
    );
    let backup = config.volumes[1].path.join(crate::vault::MARKER);
    let bytes = fs::read(&backup).unwrap();
    fs::remove_file(&backup).unwrap();
    assert_eq!(
        recover_missing(&config, &shown).unwrap_err().code,
        "volume_identity_missing"
    );
    let mut identity =
        crate::vault::read_identity(&config.volumes[0].path.join(crate::vault::MARKER)).unwrap();
    identity.label = "backup".into();
    identity.volume_id = uuid::Uuid::new_v4().to_string();
    fs::write(&backup, serde_json::to_vec(&identity).unwrap()).unwrap();
    assert_eq!(
        recover_missing(&config, &shown).unwrap_err().code,
        "recovery_changed"
    );
    assert_eq!(
        open_recovered_catalog(&config, Some(&shown.markers))
            .err()
            .unwrap()
            .code,
        "recovery_changed"
    );
    assert!(!db.exists());
    fs::write(&backup, bytes).unwrap();
    fs::write(&db, b"keep").unwrap();
    assert_eq!(
        recover_missing(&config, &shown).unwrap_err().code,
        "catalog_exists"
    );
    assert_eq!(fs::read(&db).unwrap(), b"keep");
    fs::remove_file(db).unwrap();
    let recovered = recover_missing(&config, &shown).unwrap();
    assert_eq!(recovered.custody_count, 1);
    assert!(verify_sealed(&config, &proposal.plan_id).unwrap().matched);
    assert_eq!(
        recover_missing(&config, &shown).unwrap_err().code,
        "catalog_exists"
    );
}

#[test]
fn tool_preview_is_bound_to_exact_files_source_name_disk_vault_and_policy() {
    let (_dir, mut config, stage) = setup();
    let source = stage.with_file_name("offline-tools");
    fs::create_dir_all(source.join("bin")).unwrap();
    let binary = source.join("bin/runtime");
    fs::write(&binary, b"original").unwrap();
    fs::write(source.join("README"), b"instructions").unwrap();
    let name = "runtime-1.0_x64";
    let plan = keep_tools(&config, &source, name, None).unwrap();
    assert!(!plan.saved && !plan.transfer_authorized);
    assert_eq!(plan.repo_id, "local-tools/runtime-1.0_x64");
    assert_eq!(plan.source, source);
    assert_eq!(plan.files, ["README", "bin/runtime"]);
    assert_eq!(plan.size_bytes, 20);
    assert_eq!(plan.provenance, PROVENANCE_LOCAL_BASELINE);
    let token = Some(plan.preview.as_str());
    let refused = |config: &Config, source: &Path, name: &str| {
        failure(
            keep_tools(config, source, name, token),
            "tool_preview_changed",
        )
    };
    fs::write(&binary, b"modified").unwrap();
    refused(&config, &source, name);
    assert_ne!(
        keep_tools(&config, &source, name, None).unwrap().plan_id,
        plan.plan_id
    );
    fs::write(&binary, b"original").unwrap();
    let added = source.join("extra");
    fs::write(&added, b"").unwrap();
    refused(&config, &source, name);
    fs::remove_file(added).unwrap();
    let other = source.with_file_name("same-bytes");
    fs::rename(&source, &other).unwrap();
    refused(&config, &other, name);
    fs::rename(other, &source).unwrap();
    refused(&config, &source, "another");
    config.storage.min_free_bytes += 1;
    refused(&config, &source, name);
    config.storage.min_free_bytes -= 1;
    let mut backup = config.clone();
    backup.storage.default_volume = "backup".into();
    refused(&backup, &source, name);
    let (_other_dir, other_config, _) = setup();
    refused(&other_config, &source, name);
    for volume in config.volumes.iter().chain(&other_config.volumes) {
        assert!(!volume.path.join(".modelprepper-adopt").exists());
        assert!(!volume.path.join("preserved").exists());
    }
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    let saved = keep_tools(&config, &source, name, token).unwrap();
    assert!(saved.saved && !saved.transfer_authorized);
    assert_eq!(saved.preview, plan.preview);
    assert_eq!(saved.destination, plan.destination);
    assert_eq!(fs::read(&binary).unwrap(), b"original");
    let target = saved.destination.join("bin/runtime");
    assert_eq!(fs::read(&target).unwrap(), b"original");
    let verified = verify_sealed(&config, &saved.plan_id).unwrap();
    assert!(verified.matched);
    assert_eq!(verified.provenance, PROVENANCE_LOCAL_BASELINE);
    assert_eq!(verified.resolved_revision.len(), 40);
    assert_eq!(
        verified.bundle_path.as_deref(),
        Some(saved.destination.as_path())
    );
    assert!(
        serde_json::to_value(&verified)
            .unwrap()
            .get("bundle_path")
            .is_none()
    );
    assert_eq!(
        keep_tools(&config, &source, name, token).unwrap().plan_id,
        saved.plan_id
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);
    let replica = replica(&config, &saved.plan_id, "backup").unwrap();
    let backup_check = verify_sealed_on_volume(&config, &saved.plan_id, Some("backup")).unwrap();
    assert_eq!(backup_check.bundle_path, Some(replica.path));
    fs::write(&target, b"modified").unwrap();
    let mismatch = verify_sealed(&config, &saved.plan_id).unwrap();
    assert!(!mismatch.matched && mismatch.bundle_path.is_none());
    fs::write(&target, b"original").unwrap();
    fs::remove_file(saved.destination.join(BUNDLE_NAME)).unwrap();
    let unbundled = verify_sealed(&config, &saved.plan_id).unwrap();
    assert!(unbundled.matched && unbundled.bundle_path.is_none());
}

#[test]
fn tool_sources_need_a_portable_name_a_dedicated_folder_and_room_on_disk() {
    let (_dir, mut config, stage) = setup();
    let source = stage.with_file_name("tools");
    fs::create_dir(&source).unwrap();
    for name in [
        "",
        "A/B",
        "A/",
        "..",
        "CON",
        "nul.zip",
        "Bad.",
        "a..b",
        "not portable",
        "Δ",
        "-flag",
        &"a".repeat(97),
    ] {
        failure(
            keep_tools(&config, &source, name, None),
            "invalid_tool_name",
        );
    }
    let preview = |root: &Path| keep_tools(&config, root, "runtime", None);
    failure(preview(&source), "empty_revision");
    failure(preview(&config.volumes[0].path), "overlapping_vault_paths");
    fs::create_dir_all(config.stage_dir()).unwrap();
    failure(preview(&config.stage_dir()), "unsafe_tool_source");
    fs::write(source.join("app"), b"binary").unwrap();
    for name in [BUNDLE_NAME, "ModelPrepper-Bundle.JSON", ".env"] {
        let hidden = source.join(name);
        fs::write(&hidden, b"private").unwrap();
        failure(preview(&source), "unsafe_tool_source");
        assert_eq!(fs::read(&hidden).unwrap(), b"private");
        fs::remove_file(hidden).unwrap();
    }
    let hidden = source.join("subdir/.hidden");
    fs::create_dir_all(&hidden).unwrap();
    failure(preview(&source), "unsafe_tool_source");
    fs::remove_dir(&hidden).unwrap();
    #[cfg(unix)]
    {
        let link = source.join("alias");
        std::os::unix::fs::symlink(source.join("app"), &link).unwrap();
        failure(preview(&source), "unsafe_path");
        fs::remove_file(link).unwrap();
    }
    config.storage.max_stored_bytes = 5;
    failure(
        keep_tools(&config, &source, "runtime", None),
        "storage_ceiling_reached",
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
}

#[test]
fn git_lfs_pointer_rejected_for_new_and_legacy_tool_kits() {
    let (_dir, config, stage) = setup();
    let source = stage.with_file_name("tools");
    let parent = stage.with_file_name("exports");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&parent).unwrap();
    let runner = source.join("runner");
    fs::write(&runner, b"payload").unwrap();
    let preview = keep_tools(&config, &source, "runtime", None).unwrap();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 7\n",
        digest(b"payload")
    );
    fs::write(&runner, &pointer).unwrap();
    for token in [None, Some(preview.preview.as_str())] {
        failure(
            keep_tools(&config, &source, "runtime", token),
            "git_lfs_pointer",
        );
    }
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    assert!(!preview.destination.exists());

    // Recreate an older v1 kit whose stored bytes are indeed just the pointer.
    let files = [
        serde_json::json!({"path":"runner","sha256":digest(pointer.as_bytes()),"size_bytes":pointer.len()}),
    ];
    let revision = digest(&serde_json::to_vec(&("modelprepper.tools.v1", files)).unwrap());
    let saved = import_baseline(
        &config,
        &source,
        "local-tools/runtime",
        &revision[..40],
        "primary",
    )
    .unwrap();
    assert!(verify_sealed(&config, &saved.plan_id).unwrap().matched);
    failure(
        restore_tools(&config, &saved.plan_id, &parent, None),
        "git_lfs_pointer",
    );
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(&runner).unwrap(), pointer);
}

#[test]
fn too_many_tool_files_are_refused_before_publishing() {
    let (_dir, config, stage) = setup();
    let source = stage.with_file_name("tools");
    fs::create_dir(&source).unwrap();
    for i in 0..1025 {
        fs::write(source.join(format!("tool-{i}")), b"").unwrap();
    }
    failure(
        keep_tools(&config, &source, "runtime", None),
        "too_many_files",
    );
    assert!(!config.volumes[0].path.join(".modelprepper-adopt").exists());
}

fn restore_fixture() -> (tempfile::TempDir, Config, ToolReceipt, PathBuf) {
    let (dir, config, stage) = setup();
    let source = stage.with_file_name("tools");
    let parent = stage.with_file_name("exports");
    fs::create_dir_all(source.join("bin")).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::write(source.join("bin/runner"), b"runner").unwrap();
    fs::write(source.join("README"), b"notes").unwrap();
    let preview = keep_tools(&config, &source, "runtime", None).unwrap();
    let saved = keep_tools(&config, &source, "runtime", Some(&preview.preview)).unwrap();
    (dir, config, saved, parent)
}

#[test]
fn restore_tools_rechecks_the_original_and_writes_only_the_selected_payload() {
    let (_dir, config, kit, parent) = restore_fixture();
    let restore = |token| restore_tools(&config, &kit.plan_id, &parent, token);
    let plan = restore(None).unwrap();
    assert!(!plan.restored && !plan.transfer_authorized);
    assert_eq!(plan.repo_id, kit.repo_id);
    assert_eq!(plan.source, kit.destination);
    assert_eq!(plan.files, kit.files);
    assert_eq!(plan.size_bytes, 11);
    assert_eq!(plan.provenance, PROVENANCE_LOCAL_BASELINE);
    assert_eq!(
        plan.destination,
        parent.join(format!("runtime-{}", &kit.plan_id[..12]))
    );
    assert!(!plan.destination.exists());
    let token = Some(plan.preview.as_str());
    failure(restore(Some("invalid")), "tool_preview_changed");
    let binary = plan.source.join("bin/runner");
    fs::write(&binary, b"CHANGE").unwrap();
    failure(restore(None), "hash_mismatch");
    failure(restore(token), "hash_mismatch");
    assert!(!plan.destination.exists());
    fs::write(&binary, b"runner").unwrap();
    let saved = restore(token).unwrap();
    assert!(saved.restored && !saved.transfer_authorized);
    assert_eq!(plan.preview, saved.preview);
    assert_eq!(fs::read(binary).unwrap(), b"runner");
    assert_eq!(
        fs::read(saved.destination.join("bin/runner")).unwrap(),
        b"runner"
    );
    assert_eq!(
        fs::read(saved.destination.join("README")).unwrap(),
        b"notes"
    );
    assert!(!saved.destination.join(BUNDLE_NAME).exists());
    assert_eq!(collect_files(&saved.destination).unwrap(), saved.files);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);
    fs::write(saved.destination.join("README"), b"mine").unwrap();
    failure(restore(token), "destination_conflict");
    assert_eq!(fs::read(saved.destination.join("README")).unwrap(), b"mine");
}

#[test]
fn restore_tools_rejects_unsafe_or_changed_parents_and_checks_the_shared_reserve() {
    let (_dir, mut config, kit, parent) = restore_fixture();
    let plan = restore_tools(&config, &kit.plan_id, &parent, None).unwrap();
    let confirm = |p: &Path| restore_tools(&config, &kit.plan_id, p, Some(&plan.preview));
    failure(confirm(Path::new("relative")), "invalid_restore_parent");
    failure(confirm(&parent.join("absent")), "invalid_restore_parent");
    // Joining onto a Windows verbatim path resolves ".." before validation.
    // Supply the same literal input a user would type on every platform.
    let mut traversal = parent.as_os_str().to_owned();
    traversal.push(std::path::MAIN_SEPARATOR_STR);
    traversal.push("..");
    assert!(Path::new(&traversal).ends_with(".."));
    failure(confirm(Path::new(&traversal)), "invalid_restore_parent");
    failure(confirm(parent.parent().unwrap()), "overlapping_vault_paths");
    failure(confirm(&config.catalog_path), "overlapping_vault_paths");
    failure(confirm(&config.volumes[0].path), "overlapping_vault_paths");
    fs::create_dir_all(config.stage_dir()).unwrap();
    failure(confirm(&config.stage_dir()), "invalid_restore_parent");
    let other = parent.with_file_name("other exports");
    fs::create_dir(&other).unwrap();
    failure(confirm(&other), "tool_preview_changed");
    #[cfg(unix)]
    {
        let alias = parent.with_file_name("alias");
        std::os::unix::fs::symlink(&parent, &alias).unwrap();
        failure(confirm(&alias), "unsafe_vault_path");
        std::os::unix::fs::symlink(&other, &plan.destination).unwrap();
        failure(confirm(&parent), "unsafe_vault_path");
        fs::remove_file(&plan.destination).unwrap();
        assert!(fs::read_dir(&other).unwrap().next().is_none());
    }
    fs::rename(&parent, parent.with_file_name("original")).unwrap();
    fs::create_dir(&parent).unwrap();
    failure(confirm(&parent), "tool_preview_changed");
    config.storage.min_free_bytes = crate::settings::UNLIMITED;
    failure(
        restore_tools(&config, &kit.plan_id, &parent, None),
        "insufficient_space",
    );
    assert!(!plan.destination.exists());
}

#[test]
fn interrupted_restore_leaves_new_and_unrelated_files_untouched() {
    let (_dir, config, kit, parent) = restore_fixture();
    let plan = restore_tools(&config, &kit.plan_id, &parent, None).unwrap();
    let result = tools::restore_with(
        &config,
        &kit.plan_id,
        &parent,
        Some(&plan.preview),
        |root| {
            if root.join("README").exists() {
                fs::create_dir(root.join("bin")).unwrap();
                fs::write(root.join("bin/runner"), b"mine").unwrap();
            }
            Ok(())
        },
        &mut |_, _| {},
    );
    failure(result, "tool_restore_incomplete");
    assert_eq!(fs::read(plan.destination.join("README")).unwrap(), b"notes");
    assert_eq!(
        fs::read(plan.destination.join("bin/runner")).unwrap(),
        b"mine"
    );
    failure(
        restore_tools(&config, &kit.plan_id, &parent, Some(&plan.preview)),
        "destination_conflict",
    );
    assert_eq!(
        fs::read(plan.destination.join("bin/runner")).unwrap(),
        b"mine"
    );
}

#[test]
fn restore_tools_refuses_normal_baselines_and_never_silently_switches_to_a_replica() {
    let (_dir, config, kit, parent) = restore_fixture();
    for repo in ["example/model", "local-tools/pretend"] {
        let ordinary = import_baseline(&config, &kit.source, repo, REVISION, "primary").unwrap();
        failure(
            restore_tools(&config, &ordinary.plan_id, &parent, None),
            "not_tool_bundle",
        );
    }
    let plan = restore_tools(&config, &kit.plan_id, &parent, None).unwrap();
    replica(&config, &kit.plan_id, "backup").unwrap();
    let marker = config.volumes[0].path.join(crate::vault::MARKER);
    fs::remove_file(marker).unwrap();
    failure(
        restore_tools(&config, &kit.plan_id, &parent, Some(&plan.preview)),
        "volume_unavailable",
    );
    assert!(!plan.destination.exists());
}

#[cfg(unix)]
#[test]
fn restore_tools_rejects_linked_source_after_preview() {
    let (_dir, config, kit, parent) = restore_fixture();
    let plan = restore_tools(&config, &kit.plan_id, &parent, None).unwrap();
    let bin = plan.source.join("bin");
    fs::rename(&bin, plan.source.join("old")).unwrap();
    std::os::unix::fs::symlink(kit.source.join("bin"), &bin).unwrap();
    failure(
        restore_tools(&config, &kit.plan_id, &parent, Some(&plan.preview)),
        "unsafe_path",
    );
    assert!(!plan.destination.exists());
}

#[test]
fn replica_prechecks_bundle_helpers_and_scan_classify_anomalies() {
    let (dir, config, stage) = setup();
    let root = fs::canonicalize(dir.path()).unwrap();
    let proposal = seal(&config, &stage);
    let plan = &proposal.plan_id;

    // Missing plan_id and same-volume replication fail closed before copying.
    assert_eq!(
        replica(&config, &"0".repeat(64), "backup")
            .unwrap_err()
            .code,
        "revision_not_sealed"
    );
    assert_eq!(
        replica(&config, plan, "primary").unwrap_err().code,
        "replica_same_volume"
    );

    // Mismatched ReplicaExpectation fails with replica_changed.
    let st = status(&config).unwrap();
    let p_id = st
        .volumes
        .iter()
        .find(|v| v.label == "primary")
        .unwrap()
        .volume_id
        .as_str();
    let b_id = st
        .volumes
        .iter()
        .find(|v| v.label == "backup")
        .unwrap()
        .volume_id
        .as_str();
    assert_eq!(
        replica_for_with_progress(
            &config,
            plan,
            "backup",
            ReplicaExpectation {
                vault_id: "wrong-vault",
                source_volume_id: p_id,
                destination_volume_id: b_id,
            },
            |_, _| true,
        )
        .unwrap_err()
        .code,
        "replica_changed"
    );

    // Stop BeforeCatalog, protect the plan, then run replica again to hit existing-destination verification + sidecar write.
    assert_eq!(
        replica_with(
            &config,
            plan,
            "backup",
            None,
            Some(ReplicaStop::BeforeCatalog),
            |_, _| true,
        )
        .unwrap_err()
        .code,
        "replica_interrupted"
    );
    crate::vault::protect::protect_plan(&config, plan, Some("pin")).unwrap();
    let copied = replica_for_with_progress(
        &config,
        plan,
        "backup",
        ReplicaExpectation {
            vault_id: &st.vault_id,
            source_volume_id: p_id,
            destination_volume_id: b_id,
        },
        |_, _| true,
    )
    .unwrap();
    assert!(
        Path::new(&copied.path)
            .join(".modelprepper-protected.json")
            .is_file()
    );

    // Tampered existing replica bundle triggers conflict on replica retry, and scan/helper checks work offline.
    let backup_bundle = sealed_bundle_file(&config.volumes[1].path, REVISION);
    rewrite_bundle(&backup_bundle, |doc| {
        doc["bundle_id"] = serde_json::json!("f".repeat(64));
    });
    let mut compat_a =
        serde_json::json!({"files": [{"path": "a", "sha256": "11", "sha512": "22"}]});
    let compat_b = serde_json::json!({"files": [{"path": "a", "sha256": "11"}]});
    assert!(super::bundle_bytes_compatible(
        &serde_json::to_vec(&compat_a).unwrap(),
        &serde_json::to_vec(&compat_b).unwrap(),
    ));
    compat_a["files"] = serde_json::json!([]);
    assert!(!super::bundle_bytes_compatible(
        &serde_json::to_vec(&compat_a).unwrap(),
        &serde_json::to_vec(&compat_b).unwrap(),
    ));
    assert!(!super::bundle_bytes_compatible(b"{", b"{}"));

    // sealed_status, directory_exists, load_custody, is_tool_kit, and rebuild anomaly detection.
    let scratch = root.join("restore-helpers");
    fs::create_dir_all(&scratch).unwrap();
    let sample_bytes = b"payload";
    fs::write(scratch.join("bad.bin"), b"corrupt").unwrap();
    let mf = |p: &str| super::ManifestFile {
        path: p.into(),
        sha256: digest(sample_bytes),
        size_bytes: sample_bytes.len() as u64,
    };
    assert_eq!(
        super::sealed_status(&scratch, &mf("../bad"), None),
        "mismatch"
    );
    assert_eq!(
        super::sealed_status(&scratch, &mf("absent.bin"), None),
        "missing"
    );
    assert_eq!(
        super::sealed_status(&scratch, &mf("bad.bin"), None),
        "mismatch"
    );
    assert!(super::directory_exists(&scratch).unwrap());
    assert!(!super::directory_exists(&scratch.join("nope")).unwrap());
    let fpath = scratch.join("file.txt");
    fs::write(&fpath, b"x").unwrap();
    assert_eq!(
        super::directory_exists(&fpath).unwrap_err().code,
        "unsafe_path"
    );

    let catalog = crate::vault::open_catalog(&config, false).unwrap();
    assert!(
        super::load_custody(&catalog, &"0".repeat(64))
            .unwrap()
            .is_none()
    );
    let sealed_row = super::load_custody(&catalog, plan).unwrap().unwrap();
    assert!(!super::is_tool_kit(&sealed_row).unwrap());
    drop(catalog);

    // Rebuild flags unbundled 40-hex revision directories and non-file modelprepper-bundle.json entries.
    fs::create_dir_all(
        config.volumes[1]
            .path
            .join("preserved/example/unbundled")
            .join(REVISION),
    )
    .unwrap();
    fs::create_dir_all(
        config.volumes[1]
            .path
            .join("preserved/example/dir-bundle")
            .join(REVISION)
            .join("modelprepper-bundle.json"),
    )
    .unwrap();
    let rebuilt = rebuild(&config).unwrap();
    assert!(!rebuilt.unbundled_directories.is_empty());
    assert!(!rebuilt.damaged.is_empty());
}

#[test]
fn file_checkpoints_cancel_without_publishing_and_resume_verified_staging() {
    let (_dir, config, stage) = setup();
    let proposal = seal(&config, &stage);
    let plan = &proposal.plan_id;
    let mut calls = Vec::new();
    let cancelled = verify_sealed_with_progress(&config, plan, None, |done, total| {
        calls.push((done, total));
        done == 0
    });
    assert_eq!(cancelled.err().unwrap().code, "verification_cancelled");
    let n = calls[0].1;
    assert!(n >= 2);
    assert_eq!(calls, [(0, n), (1, n)]);
    assert!(verify_sealed(&config, plan).unwrap().matched);
    for stop in [0, n + 1, 2 * n] {
        let mut calls = Vec::new();
        let copy = replica_with(&config, plan, "backup", None, None, |done, total| {
            assert_eq!(total, 2 * n);
            calls.push(done);
            done < stop
        });
        assert_eq!(copy.err().unwrap().code, "replica_cancelled");
        assert_eq!(calls, (0..=stop).collect::<Vec<_>>());
        assert!(!sealed_bundle_file(&config.volumes[1].path, REVISION).exists());
        assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 0);
    }
    let mut calls = Vec::new();
    replica_with(&config, plan, "backup", None, None, |done, total| {
        calls.push((done, total));
        true
    })
    .unwrap();
    assert_eq!(calls.last(), Some(&(2 * n, 2 * n)));
    assert!(
        verify_sealed_on_volume(&config, plan, Some("backup"))
            .unwrap()
            .matched
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM replicas"), 1);
}

#[test]
fn missing_bundle_fails_verify_and_coexisting_legacy_and_selection_rebuild_together() {
    let (dir, config, stage) = setup();
    let temp_root = fs::canonicalize(dir.path()).unwrap();
    // Publish a legacy baseline bundle under the repo + revision root first.
    let baseline_src = temp_root.join("legacy-src");
    fs::create_dir(&baseline_src).unwrap();
    fs::write(baseline_src.join("legacy.bin"), b"legacy-payload").unwrap();
    let base =
        import_baseline(&config, &baseline_src, "example/model", REVISION, "primary").unwrap();
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);

    // Seal a nested 16-hex selection bundle under the same repo + revision parent directory.
    let proposal = seal(&config, &stage);
    let plan = &proposal.plan_id;
    assert_ne!(base.plan_id, *plan);
    let verified = verify_sealed(&config, plan).unwrap();
    let bundle_path = verified
        .bundle_path
        .unwrap()
        .join(crate::vault::seal::BUNDLE_NAME);
    assert!(bundle_path.is_file());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 2);

    // Rebuilding discovers BOTH the legacy root bundle AND the nested 16-hex selection bundle.
    fs::remove_dir_all(&config.catalog_path).unwrap();
    let rebuilt = rebuild(&config).unwrap();
    assert_eq!(rebuilt.status, "rebuilt");
    assert_eq!(rebuilt.custody_count, 2);

    // Deleting modelprepper-bundle.json on a replica causes replica verify_sealed to fail.
    replica(&config, plan, "backup").unwrap();
    let rep_verified = verify_sealed_on_volume(&config, plan, Some("backup")).unwrap();
    fs::remove_file(
        rep_verified
            .bundle_path
            .unwrap()
            .join(crate::vault::seal::BUNDLE_NAME),
    )
    .unwrap();
    assert!(verify_sealed_on_volume(&config, plan, Some("backup")).is_err());

    // Deleting the primary bundle clears bundle_path and flags unbundled on rebuild.
    fs::remove_file(&bundle_path).unwrap();
    assert!(verify_sealed(&config, plan).unwrap().bundle_path.is_none());
}

#[test]
fn sidecar_reservation_blocks_payload_collision() {
    for reserved in [
        ".modelprepper-protected.json",
        ".MODELPREPPER-PROTECTED.JSON",
        ".modelprepper-protected.tmp-1",
        "0123456789abcdef/.modelprepper-protected.json",
        "0123456789ABCDEF/MODELPREPPER-BUNDLE.JSON",
        "0123456789abcdef/.modelprepper-protected.tmp-abc",
    ] {
        let err = crate::vault::seal::check_bundle_paths([reserved].into_iter()).unwrap_err();
        assert_eq!(err.code, "destination_conflict", "{reserved}");
    }
    assert!(
        crate::vault::seal::check_bundle_paths(["subdir/model.safetensors"].into_iter()).is_ok()
    );
}
