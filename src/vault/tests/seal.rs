use super::*;
use crate::{
    fixture::{Server, response},
    hub::{CapturedEvidence, Resolution},
    inventory::{
        EvidenceStatus, HashAlgorithm, Inventory, LicenseEvidence, Role, Source, SourceFile,
        UpstreamHash,
    },
    plan::{Blocker, digest},
    transfer::KernelSocketBuffers,
    vault::{Decision, initialize},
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
    let mut config = crate::Config::default_for(root.join("catalog"), root.join("models"));
    config.storage.min_free_bytes = 1024 * 1024;
    initialize(&config).unwrap();
    let stage = root.join("stage");
    (dir, config, stage)
}

fn kernel() -> KernelSocketBuffers {
    KernelSocketBuffers {
        receive_bytes: 16_384,
        send_bytes: 32_768,
    }
}

fn source() -> Source {
    Source {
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
    files_for(&bodies())
}

fn files_for(entries: &[(&str, &[u8], Role)]) -> Vec<SourceFile> {
    entries
        .iter()
        .copied()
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

fn save(config: &crate::Config) -> crate::vault::Proposal {
    save_inventory(config, inventory())
}

fn save_inventory(config: &crate::Config, inventory: Inventory) -> crate::vault::Proposal {
    let catalog = super::super::open_catalog(config, false).unwrap();
    let status = super::super::report(&catalog, config).unwrap();
    let volume = status
        .volumes
        .iter()
        .find(|volume| volume.label == config.storage.default_volume)
        .unwrap();
    let text = String::from_utf8(LICENSE.to_vec()).unwrap();
    super::super::review::save(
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
                text,
            }],
        },
        (
            status.vault_id,
            volume.volume_id.clone(),
            volume.available_bytes.unwrap(),
        ),
    )
    .unwrap()
}

fn granted(config: &crate::Config) -> crate::vault::Proposal {
    grant_inventory(config, inventory())
}

fn grant_inventory(config: &crate::Config, inventory: Inventory) -> crate::vault::Proposal {
    let proposal = save_inventory(config, inventory);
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

fn stage_all(path: &Path, files: &[SourceFile]) -> RevisionStage {
    let mut session = RevisionStage::create(path, &source(), files).unwrap();
    for (_, body, _) in bodies() {
        let server = Server::new(vec![ranged(body)]);
        let segment = session
            .stage_next_with(
                &crate::http::Http::fixture(&server.origin),
                &server.origin,
                body.len() as u64,
            )
            .unwrap();
        assert!(
            server
                .finish()
                .remove(0)
                .to_ascii_lowercase()
                .contains("bytes=")
        );
        assert!(!segment.path.is_empty());
    }
    assert!(session.is_staged().unwrap());
    session
}

fn custody_count(config: &crate::Config) -> i64 {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog
        .db
        .query_row("SELECT COUNT(*) FROM custody", [], |row| row.get(0))
        .unwrap()
}

fn published(config: &crate::Config) -> PathBuf {
    let catalog = super::super::open_catalog(config, false).unwrap();
    let status = super::super::report(&catalog, config).unwrap();
    let names: Vec<&str> = bodies().into_iter().map(|(name, _, _)| name).collect();
    let selection = adoption::selection_id("transformers-safetensors-v1", &names);
    adoption::selection_publish_dir(
        &status.volumes[0].path,
        "example/model",
        REVISION,
        &selection,
    )
}

#[test]
fn reservation_space_rejects_a_reserve_that_does_not_fit() {
    assert!(reservation_fits(11, 6, 5).is_ok());
    assert_eq!(
        reservation_fits(10, 6, 5).err().unwrap().code,
        "insufficient_space"
    );
    assert_eq!(
        reservation_fits(1, u64::MAX, 1).err().unwrap().code,
        "size_overflow"
    );
    // Separate filesystems check stage overhead and destination reserve independently.
    assert!(workspace_admission_fits(false, 12, 15, 10, 10, 2, 5).is_ok());
    assert_eq!(
        workspace_admission_fits(false, 11, 15, 10, 10, 2, 5)
            .err()
            .unwrap()
            .code,
        "insufficient_space"
    );
    assert_eq!(
        workspace_admission_fits(false, 12, 14, 10, 10, 2, 5)
            .err()
            .unwrap()
            .code,
        "insufficient_space"
    );
    // Shared filesystem requires remaining stage + copy + overhead + reserve together.
    assert!(workspace_admission_fits(true, 27, 27, 10, 10, 2, 5).is_ok());
    assert_eq!(
        workspace_admission_fits(true, 26, 26, 10, 10, 2, 5)
            .err()
            .unwrap()
            .code,
        "insufficient_space"
    );
    assert_eq!(
        workspace_admission_fits(true, 100, 100, u64::MAX, 1, 0, 0)
            .err()
            .unwrap()
            .code,
        "size_overflow"
    );
    assert_eq!(
        workspace_admission_fits(false, 100, 100, u64::MAX, 1, 1, 0)
            .err()
            .unwrap()
            .code,
        "size_overflow"
    );
}

#[test]
fn fetch_seals_one_granted_revision_and_does_not_claim_a_load() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    assert!(proposal.review.workspace_bytes.is_none());
    assert!(!proposal.transfer_authorized);
    let order: Vec<&[u8]> = bodies().into_iter().map(|(_, body, _)| body).collect();
    assert_eq!(
        digest(include_bytes!("../../../examples/readiness/config.json")),
        "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
    );
    assert_eq!(
        digest(include_bytes!("../../../examples/readiness/tokenizer.json")),
        "afbf9d0f3560b0fd7795e81c42a0a79ee6b6fc67e064f77826aee642cad28d91"
    );
    assert_eq!(
        digest(include_bytes!(
            "../../../examples/readiness/model.safetensors"
        )),
        "9a129038d9a00aed0cf6a7ea059ca50a813449061ab87848cf1a13eafdf33b2c"
    );
    assert_eq!(
        digest(include_bytes!(
            "../../../examples/readiness/chat_template.jinja"
        )),
        "52ed09e8448c395a40c52b4d91dc1818070d481a6afd2354b2653956dbf2dfc5"
    );
    let server = Server::new(order.iter().copied().map(ranged).collect());
    let seal = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::fixture(&server.origin),
        &server.origin,
        kernel(),
        None,
    )
    .unwrap();
    let catalog = open_catalog(&config, false).unwrap();
    let reserved: i64 = catalog
        .db
        .query_row(
            "SELECT payload_bytes FROM period_charges WHERE plan_id=?1",
            [&proposal.plan_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        u64::try_from(reserved).unwrap(),
        proposal.review.payload_bytes
    );
    drop(catalog);
    let requests = server.finish();
    assert_eq!(requests.len(), order.len());
    for request in &requests {
        let text = request.to_ascii_lowercase();
        assert!(text.contains("bytes="), "{text}");
        assert!(!text.contains("accept-encoding"), "{text}");
    }
    assert!(
        seal.transfer_authorized,
        "a fetch runs only under an approved grant"
    );
    assert!(seal.workspace_bytes.is_none());
    assert_eq!(seal.provenance, PROVENANCE_RANGED_HTTPS);
    assert_eq!(seal.file_count, 5);
    assert!(seal.path.join("modelprepper-bundle.json").is_file());
    let bundle: serde_json::Value =
        serde_json::from_slice(&fs::read(seal.path.join("modelprepper-bundle.json")).unwrap())
            .unwrap();
    assert_eq!(bundle["schema_version"], 1);
    assert_eq!(bundle["bundle_id"], proposal.plan_id);
    assert!(bundle.get("sealed_at").is_none());
    assert_eq!(bundle["provenance"], PROVENANCE_RANGED_HTTPS);
    assert_eq!(bundle["files"].as_array().unwrap().len(), 5);
    assert!(!stage.join(&proposal.plan_id).exists());
    assert_eq!(
        fs::read(seal.path.join("model.safetensors")).unwrap(),
        include_bytes!("../../../examples/readiness/model.safetensors")
    );
    assert_eq!(custody_count(&config), 1);
    let catalog = super::super::open_catalog(&config, false).unwrap();
    let provenance: String = catalog
        .db
        .query_row("SELECT provenance FROM custody", [], |row| row.get(0))
        .unwrap();
    drop(catalog);
    assert_eq!(provenance, PROVENANCE_RANGED_HTTPS);
    let again = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::fixture("http://127.0.0.1:9"),
        "http://127.0.0.1:9",
        kernel(),
        None,
    )
    .unwrap();
    assert_eq!(again.path, seal.path);
    assert_eq!(custody_count(&config), 1);
    let shown = crate::vault::show_proposal(&config, &proposal.plan_id).unwrap();
    assert_eq!(shown.decision, Decision::Approved);
    assert!(shown.transfer_authorized);
    assert!(shown.review.workspace_bytes.is_none());
    let approved_again =
        crate::vault::decide(&config, &proposal.plan_id, Decision::Approved).unwrap();
    assert_eq!(approved_again.decision, Decision::Approved);
    assert_eq!(approved_again.decided_at, shown.decided_at);
    let recipe =
        crate::readiness::Recipe::parse(include_str!("../../../examples/recipe.json")).unwrap();
    let report = crate::readiness::preflight(&recipe, &seal.path, None, false, None).unwrap();
    assert!(!report.network_contact);
    assert!(!report.executed);
    assert!(!report.vault_mutated);
    assert!(!report.transfer_authorized);
    assert_eq!(report.integrity, "matched");
    assert_eq!(report.runtime_retention, "named");
    assert_eq!(report.offline_readiness, "untested");
    assert_ne!(report.offline_readiness, "load_passed");
    assert!(report.next.contains("named or remote"), "{}", report.next);
}

#[test]
fn progress_pauses_before_requests_and_sealing_then_resumes_the_same_charge() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    let plan = &proposal.plan_id;
    let total = proposal.review.payload_bytes;
    let split = LICENSE.len().div_ceil(2);
    let chunk = |start: usize, end: usize| {
        let range = format!(
            "Content-Range: bytes {start}-{}/{}\r\n",
            end - 1,
            LICENSE.len()
        );
        response(206, &range, &LICENSE[start..end])
    };
    let first = chunk(0, split);
    // One byte is read on the interrupted attempt but none is committed.
    let truncated = first[..first.len() - split + 1].to_vec();
    let mut responses = vec![truncated, first, chunk(split, LICENSE.len())];
    responses.extend(bodies().iter().skip(1).map(|(_, body, _)| ranged(body)));
    let server = Server::new(responses);
    let origin = server.origin.clone();
    let http = crate::http::Http::fixture(&origin);
    let io = watch::WatchIo {
        now: 1_794_139_200,
        segment_bytes: split as u64,
        ..fetch_io(&http, &origin, kernel(), None).unwrap()
    };
    let pause_at = |boundary| {
        let mut checkpoints = Vec::new();
        let error = fetch_in_period_with_progress(&config, plan, &stage, &io, |done, size| {
            assert_eq!(size, total);
            checkpoints.push(done);
            done < boundary
        })
        .unwrap_err();
        assert_eq!(error.code, "transfer_paused");
        assert!(stage.join(plan).is_dir());
        assert!(!published(&config).exists());
        assert_eq!(custody_count(&config), 0);
        let session = RevisionStage::open(&stage.join(plan), &source(), &files()).unwrap();
        assert_eq!(session.committed_bytes().unwrap(), boundary);
        checkpoints
    };
    assert_eq!(pause_at(0), [0]);
    assert_eq!(
        crate::vault::status(&config)
            .unwrap()
            .payload_reads
            .body_bytes,
        0
    );
    assert_eq!(pause_at(split as u64), [0, 0, split as u64]);
    let mut expected = vec![split as u64];
    let mut committed = 0;
    for (_, body, _) in bodies() {
        committed += body.len() as u64;
        expected.push(committed);
    }
    assert_eq!(pause_at(total), expected);
    let requests = server.finish();
    assert!(requests[2].contains(&format!("bytes={split}-{}", LICENSE.len() - 1)));
    let reads = crate::vault::status(&config).unwrap().payload_reads;
    assert_eq!(reads.body_bytes, total + 1);
    assert_eq!(reads.unfinished_attempts, 0);

    // The completed stage can be sealed without another request.
    let mut events = Vec::new();
    let seal = fetch_in_period_with_progress(&config, plan, &stage, &io, |done, size| {
        events.push((done, size));
        true
    })
    .unwrap();
    assert_eq!(events, [(total, total)]);
    assert_eq!(seal.size_bytes, total);
    assert_eq!(custody_count(&config), 1);
    assert!(!stage.join(plan).exists());
    let catalog = open_catalog(&config, false).unwrap();
    let charged: i64 = catalog
        .db
        .query_row(
            "SELECT SUM(payload_bytes) FROM period_charges WHERE plan_id=?1",
            [plan],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(u64::try_from(charged).unwrap(), total);
}

#[test]
fn resume_rechecks_the_grant_before_progress_or_requests() {
    let (_dir, mut config, stage) = setup();
    let proposal = granted(&config);
    let plan = &proposal.plan_id;
    let server = Server::new(vec![ranged(LICENSE)]);
    let http = crate::http::Http::fixture(&server.origin);
    let io = fetch_io(&http, &server.origin, kernel(), None).unwrap();
    let paused = fetch_in_period_with_progress(&config, plan, &stage, &io, |done, _| done == 0);
    assert_eq!(paused.unwrap_err().code, "transfer_paused");
    config.transfer.max_transfer_bytes_per_period += 1;
    let retry = fetch_in_period_with_progress(&config, plan, &stage, &io, |_, _| {
        panic!("a changed grant must stop the retry before a progress callback")
    });
    assert_eq!(retry.unwrap_err().code, "grant_dropped");
    assert_eq!(server.finish().len(), 1);
    let session = RevisionStage::open(&stage.join(plan), &source(), &files()).unwrap();
    assert_eq!(session.committed_bytes().unwrap(), LICENSE.len() as u64);
    assert_eq!(custody_count(&config), 0);
}

#[test]
fn fetch_without_a_grant_does_not_open_a_stage() {
    let (_dir, config, stage) = setup();
    let proposal = save(&config);
    let error = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::default(),
        "https://huggingface.co",
        kernel(),
        None,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "grant_not_recorded");
    assert!(!stage.exists());
    assert_eq!(custody_count(&config), 0);
}

#[test]
fn fetch_refuses_a_stage_inside_the_volume_and_an_ignored_range() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    let inside = config.volumes[0].path.join("inside");
    let error = fetch_with(
        &config,
        &proposal.plan_id,
        &inside,
        &crate::http::Http::default(),
        "https://huggingface.co",
        kernel(),
        None,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "overlapping_vault_paths");
    assert!(!inside.exists());
    fs::create_dir_all(&stage).unwrap();
    let plan_stage = stage.join(&proposal.plan_id);
    let mut session = RevisionStage::create(&plan_stage, &source(), &files()).unwrap();
    let server = Server::new(vec![response(
        206,
        &format!("Content-Range: bytes 0-0/{}\r\n", LICENSE.len()),
        &LICENSE[..1],
    )]);
    session
        .stage_next_with(
            &crate::http::Http::fixture(&server.origin),
            &server.origin,
            1,
        )
        .unwrap();
    server.finish();
    drop(session);
    let server = Server::new(vec![response(200, "", &LICENSE[1..])]);
    let error = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::fixture(&server.origin),
        &server.origin,
        kernel(),
        None,
    )
    .err()
    .unwrap();
    server.finish();
    assert_eq!(error.code, "range_not_honored");
    assert!(!published(&config).exists());
    assert_eq!(custody_count(&config), 0);
}

#[test]
fn a_renamed_directory_without_a_bundle_is_not_a_seal() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&proposal.plan_id), &files());
    let published = published(&config);
    fs::create_dir_all(&published).unwrap();
    for (index, (name, bytes, _)) in bodies().iter().enumerate() {
        fs::write(published.join(name), bytes).unwrap();
        assert_eq!(fs::read(session.payload_path(index)).unwrap(), *bytes);
    }
    drop(session);
    let error = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::default(),
        "https://huggingface.co",
        kernel(),
        None,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "not_sealed");
    assert!(published.join("model.safetensors").is_file());
    assert!(!published.join("modelprepper-bundle.json").exists());
    assert_eq!(custody_count(&config), 0);
}

#[test]
fn a_corrupt_part_and_an_incomplete_stage_do_not_seal() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    let session = stage_all(&stage, &files());
    let mut tampered = fs::read(session.payload_path(3)).unwrap();
    tampered[0] ^= 0xff;
    fs::write(session.payload_path(3), &tampered).unwrap();
    let error = seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None)
        .err()
        .unwrap();
    assert_eq!(error.code, "hash_mismatch");
    assert!(!published(&config).exists());
    assert_eq!(custody_count(&config), 0);
    drop(session);
    let error = RevisionStage::open(&stage, &source(), &files())
        .err()
        .unwrap();
    assert_eq!(error.code, "invalid_checkpoint");

    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    let session = RevisionStage::create(&stage, &source(), &files()).unwrap();
    let error = seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None)
        .err()
        .unwrap();
    assert_eq!(error.code, "revision_not_staged");
    assert_eq!(custody_count(&config), 0);
    assert!(!published(&config).exists());
    assert!(
        !config.volumes[0]
            .path
            .join(".modelprepper-adopt")
            .join(format!("{}.reservation.json", proposal.plan_id))
            .exists()
    );
}

#[test]
fn a_changed_policy_drops_the_grant_before_custody() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&proposal.plan_id), &files());
    let mut changed = config.clone();
    changed.transfer.max_transfer_bytes_per_period += 1;
    let error = seal_staged_with(&changed, &proposal.plan_id, &session, kernel(), None)
        .err()
        .unwrap();
    assert_eq!(error.code, "grant_dropped");
    assert!(!published(&config).exists());
    assert_eq!(custody_count(&config), 0);
    assert_eq!(
        seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None)
            .err()
            .unwrap()
            .code,
        "grant_not_recorded"
    );
}

#[test]
fn seal_retry_refuses_unselected_files_without_removing_them() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    fs::create_dir_all(&stage).unwrap();
    let plan = &proposal.plan_id;
    let session = stage_all(&stage.join(plan), &files());
    let publish = |stop| seal_staged_with(&config, plan, &session, kernel(), stop);
    assert_eq!(
        publish(Some(SealStop::BeforeRename)).unwrap_err().code,
        "seal_interrupted"
    );
    let prepared = prepare(&config, plan, kernel()).unwrap();
    for name in ["model.safetensors.partial", "notes/extra.txt"] {
        let extra = prepared.copy_root.join(name);
        fs::create_dir_all(extra.parent().unwrap()).unwrap();
        fs::write(&extra, b"unexpected").unwrap();
        assert_eq!(publish(None).unwrap_err().code, "unexpected_staging_file");
        assert_eq!(fs::read(&extra).unwrap(), b"unexpected");
        assert!(!prepared.published.exists());
        assert!(prepared.reservation.is_file());
        assert_eq!(custody_count(&config), 0);
        fs::remove_file(extra).unwrap();
    }
    #[cfg(unix)]
    {
        let link = prepared.copy_root.join("linked");
        std::os::unix::fs::symlink(&stage, &link).unwrap();
        assert_eq!(publish(None).unwrap_err().code, "unsafe_path");
        assert!(!prepared.published.exists());
        assert_eq!(custody_count(&config), 0);
        fs::remove_file(link).unwrap();
    }
    publish(None).unwrap();
    assert_eq!(custody_count(&config), 1);
}

#[test]
fn interrupted_rename_and_catalog_retries_leave_one_custody_row() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&proposal.plan_id), &files());
    let error = seal_staged_with(
        &config,
        &proposal.plan_id,
        &session,
        kernel(),
        Some(SealStop::BeforeRename),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "seal_interrupted");
    assert!(!published(&config).exists());
    let reservation = config.volumes[0]
        .path
        .join(".modelprepper-adopt")
        .join(format!("{}.reservation.json", proposal.plan_id));
    assert!(reservation.is_file());
    let prepared = prepare(&config, &proposal.plan_id, kernel()).unwrap();
    let remaining = remaining_copy_bytes(&prepared.copy_root, &prepared.selected).unwrap();
    assert_eq!(remaining, 0);
    assert!(reservation_fits(prepared.min_free_bytes, remaining, prepared.min_free_bytes).is_ok());
    let damaged = &prepared.selected[0];
    let destination = crate::verify::local_path(&prepared.copy_root, &damaged.path);
    fs::write(
        destination,
        vec![0; usize::try_from(damaged.size_bytes).unwrap()],
    )
    .unwrap();
    assert_eq!(
        remaining_copy_bytes(&prepared.copy_root, &prepared.selected).unwrap(),
        damaged.size_bytes
    );
    let sealed = seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None).unwrap();
    assert!(sealed.path.join("modelprepper-bundle.json").is_file());
    assert_eq!(custody_count(&config), 1);
    assert!(!reservation.exists());

    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&proposal.plan_id), &files());
    let error = seal_staged_with(
        &config,
        &proposal.plan_id,
        &session,
        kernel(),
        Some(SealStop::BeforeCatalog),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "seal_interrupted");
    let folder = published(&config);
    assert!(folder.join("modelprepper-bundle.json").is_file());
    assert_eq!(custody_count(&config), 0);
    seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None).unwrap();
    seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None).unwrap();
    assert_eq!(custody_count(&config), 1);
    let mut bad = fs::read(folder.join("model.safetensors")).unwrap();
    bad[0] ^= 0xff;
    fs::write(folder.join("model.safetensors"), &bad).unwrap();
    let error = seal_staged_with(&config, &proposal.plan_id, &session, kernel(), None)
        .err()
        .unwrap();
    assert_eq!(error.code, "destination_conflict");
    assert!(folder.join("model.safetensors").is_file());
    assert_eq!(custody_count(&config), 1);

    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&proposal.plan_id), &files());
    let error = seal_staged_with(
        &config,
        &proposal.plan_id,
        &session,
        kernel(),
        Some(SealStop::BeforeCatalog),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "seal_interrupted");
    let mut changed = config.clone();
    changed.transfer.max_transfer_bytes_per_period += 1;
    let error = seal_staged_with(&changed, &proposal.plan_id, &session, kernel(), None)
        .err()
        .unwrap();
    assert_eq!(error.code, "grant_dropped");
    assert!(
        published(&config)
            .join("modelprepper-bundle.json")
            .is_file()
    );
    assert_eq!(custody_count(&config), 0);
}

#[test]
fn two_selections_from_one_revision_coexist_without_collision() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    let order: Vec<&[u8]> = bodies().into_iter().map(|(_, body, _)| body).collect();
    let server = Server::new(order.iter().copied().map(ranged).collect());
    let first = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::fixture(&server.origin),
        &server.origin,
        kernel(),
        None,
    )
    .unwrap();
    server.finish();
    assert!(first.path.join("modelprepper-bundle.json").is_file());
    let first_bundle: serde_json::Value =
        serde_json::from_slice(&fs::read(first.path.join("modelprepper-bundle.json")).unwrap())
            .unwrap();
    for entry in first_bundle["files"].as_array().unwrap() {
        assert_eq!(entry["sha256"].as_str().unwrap().len(), 64);
        assert_eq!(entry["sha512"].as_str().unwrap().len(), 128);
    }

    // Seal a second distinct selection of the SAME revision.
    let mut alt_inventory = inventory();
    alt_inventory
        .files
        .retain(|file| file.path != "chat_template.jinja");
    let catalog = super::super::open_catalog(&config, false).unwrap();
    let status = super::super::report(&catalog, &config).unwrap();
    let volume = &status.volumes[0];
    let text = String::from_utf8(LICENSE.to_vec()).unwrap();
    let alt_proposal = super::super::review::save(
        &catalog,
        &config,
        Resolution {
            schema_version: 1,
            mode: "resolved_inventory",
            transfer_authorized: false,
            terms_not_captured: Vec::new(),
            hub_repo_id: None,
            hub_created_at: None,
            inventory: alt_inventory,
            evidence: vec![CapturedEvidence {
                path: "LICENSE".into(),
                sha256: digest(LICENSE),
                text,
            }],
        },
        (
            status.vault_id,
            volume.volume_id.clone(),
            volume.available_bytes.unwrap(),
        ),
    )
    .unwrap();
    drop(catalog);
    super::super::grant::record_grant_with(&config, &alt_proposal.plan_id, kernel()).unwrap();
    let alt_order: Vec<&[u8]> = bodies()
        .into_iter()
        .filter(|(name, _, _)| *name != "chat_template.jinja")
        .map(|(_, body, _)| body)
        .collect();
    let server = Server::new(vec![]);
    let second = fetch_with(
        &config,
        &alt_proposal.plan_id,
        &stage,
        &crate::http::Http::fixture(&server.origin),
        &server.origin,
        kernel(),
        None,
    )
    .unwrap();
    assert_eq!(second.seeded_files, alt_order.len());
    server.finish();
    assert_ne!(first.path, second.path);
    assert!(first.path.join("modelprepper-bundle.json").is_file());
    let first_bundle: serde_json::Value =
        serde_json::from_slice(&fs::read(first.path.join("modelprepper-bundle.json")).unwrap())
            .unwrap();
    for entry in first_bundle["files"].as_array().unwrap() {
        assert_eq!(entry["sha256"].as_str().unwrap().len(), 64);
        assert_eq!(entry["sha512"].as_str().unwrap().len(), 128);
    }
    assert!(second.path.join("modelprepper-bundle.json").is_file());
    assert_eq!(custody_count(&config), 2);
    assert!(
        crate::vault::verify_sealed(&config, &proposal.plan_id)
            .unwrap()
            .matched
    );
    assert!(
        crate::vault::verify_sealed(&config, &alt_proposal.plan_id)
            .unwrap()
            .matched
    );
}

#[test]
fn retryable_segment_errors_and_provenance_allowlist_fail_closed() {
    assert!(is_retryable_segment_error(&Error::new(
        "source_unavailable",
        "transient"
    )));
    assert!(is_retryable_segment_error(&Error::new(
        "source_read_failed",
        "transient"
    )));
    assert!(is_retryable_segment_error(&Error::new(
        "size_mismatch",
        "transient"
    )));
    assert!(!is_retryable_segment_error(&Error::new(
        "hash_mismatch",
        "fatal"
    )));

    let bogus = serde_json::json!({
        "schema_version": 1,
        "bundle_id": "a".repeat(64),
        "source": {
            "endpoint": "https://huggingface.co",
            "repo_type": "model",
            "repo_id": "example/model",
            "requested_revision": "main",
            "resolved_revision": "b".repeat(40),
        },
        "profile": "publisher-safetensors-v1",
        "rights": {
            "license_id": "mit",
            "status": "matched"
        },
        "files": [{
            "path": "model.safetensors",
            "size_bytes": 4,
            "sha256": "c".repeat(64)
        }],
        "excluded": [],
        "dependencies": [],
        "provenance": "invented-provenance"
    });
    assert_eq!(
        parse_published_bundle(bogus.to_string().as_bytes())
            .unwrap_err()
            .code,
        "not_sealed"
    );
}

fn plain_bundle(policy_paths: Vec<String>, tokenizer_directory: Option<String>) -> Vec<u8> {
    let files = files()
        .into_iter()
        .map(|file| BundleFile {
            path: file.path.clone(),
            size_bytes: file.size_bytes,
            sha256: file.upstream_hash.as_ref().unwrap().value.clone(),
            sha512: None,
            upstream_hash: file.upstream_hash,
        })
        .collect();
    encode_verified_bundle(
        &"a".repeat(64),
        &source(),
        "transformers-safetensors-v1",
        "mit",
        BundleContents {
            files,
            excluded: &["README.md".into()],
            policy_paths,
            tokenizer_directory,
        },
        PROVENANCE_RANGED_HTTPS,
    )
    .unwrap()
}

/// A bundle without terms files or a tokenizer directory keeps its exact bytes.
#[test]
fn a_plain_bundle_manifest_keeps_its_bytes() {
    let bytes = plain_bundle(Vec::new(), None);
    assert_eq!(
        digest(&bytes),
        "08eaf81bb3c314e3af47d5024e23d3fe2632b308f00f785fbe7d1c9fbe0343d7"
    );
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("policy_paths"), "{text}");
    assert!(!text.contains("tokenizer_directory"), "{text}");
}

/// Terms files sit beside the verdict, which stays `matched`; the code-free
/// tokenizer directory is named for runtimes. Both round-trip through a reader.
#[test]
fn a_bundle_records_terms_apart_from_the_verdict_and_names_the_tokenizer() {
    let bytes = plain_bundle(vec!["USAGE_POLICY".into()], Some("tokenizer-compat".into()));
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["rights"]["status"], "matched");
    assert_eq!(value["rights"]["policy_paths"][0], "USAGE_POLICY");
    assert_eq!(value["tokenizer_directory"], "tokenizer-compat");
    assert!(parse_published_bundle(&bytes).is_ok());
}

/// The fetch path seals a terms file beside the matched license, names the
/// code-free tokenizer directory, and never transfers or places repository code.
#[test]
fn a_seal_keeps_terms_and_the_code_free_tokenizer_and_leaves_code_out() {
    let (_dir, config, stage) = setup();
    const TERMS: &[u8] = b"Use this model lawfully.\n";
    const COMPAT: &[u8] = br#"{"tokenizer_class":"PreTrainedTokenizerFast"}"#;
    let tokenizer = include_bytes!("../../../examples/readiness/tokenizer.json").as_slice();
    let sealed: Vec<(&str, &[u8], Role)> = vec![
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
    let mut files: Vec<SourceFile> = sealed
        .iter()
        .map(|(path, bytes, role)| entry(path, bytes, *role, true))
        .collect();
    files.push(entry(
        "tokenization_fixture.py",
        b"import os\n",
        Role::RepositoryCode,
        false,
    ));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut inventory = inventory();
    inventory.files = files;
    inventory.tokenizer_directory = Some("tokenizer-compat".into());
    inventory.validate().unwrap();
    let catalog = super::super::open_catalog(&config, false).unwrap();
    let status = super::super::report(&catalog, &config).unwrap();
    let volume = &status.volumes[0];
    let proposal = super::super::review::save(
        &catalog,
        &config,
        Resolution {
            schema_version: 1,
            mode: "resolved_inventory",
            transfer_authorized: false,
            terms_not_captured: Vec::new(),
            hub_repo_id: None,
            hub_created_at: None,
            inventory,
            evidence: vec![
                CapturedEvidence {
                    path: "LICENSE".into(),
                    sha256: digest(LICENSE),
                    text: String::from_utf8(LICENSE.to_vec()).unwrap(),
                },
                CapturedEvidence {
                    path: "USAGE_POLICY".into(),
                    sha256: digest(TERMS),
                    text: String::from_utf8(TERMS.to_vec()).unwrap(),
                },
            ],
        },
        (
            status.vault_id.clone(),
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
    assert_eq!(
        proposal.review.excluded_files,
        vec!["tokenization_fixture.py"]
    );
    let shown = crate::present::render_proposal(&proposal, false, 120);
    assert!(shown.contains("terms  USAGE_POLICY"), "{shown}");
    assert!(shown.contains("tokenizer  tokenizer-compat/"), "{shown}");
    assert!(shown.contains("1 repository code file excluded"), "{shown}");
    super::super::grant::record_grant_with(&config, &proposal.plan_id, kernel()).unwrap();
    let mut order = sealed.clone();
    order.sort_by(|a, b| a.0.cmp(b.0));
    let server = Server::new(order.iter().map(|(_, body, _)| ranged(body)).collect());
    let seal = fetch_with(
        &config,
        &proposal.plan_id,
        &stage,
        &crate::http::Http::fixture(&server.origin),
        &server.origin,
        kernel(),
        None,
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), sealed.len());
    assert!(requests.iter().all(|request| !request.contains(".py")));
    assert_eq!(seal.file_count, sealed.len());
    let bundle: serde_json::Value =
        serde_json::from_slice(&fs::read(seal.path.join("modelprepper-bundle.json")).unwrap())
            .unwrap();
    assert_eq!(bundle["rights"]["status"], "matched");
    assert_eq!(bundle["rights"]["policy_paths"][0], "USAGE_POLICY");
    assert_eq!(bundle["tokenizer_directory"], "tokenizer-compat");
    assert_eq!(bundle["excluded"][0], "tokenization_fixture.py");
    assert_eq!(fs::read(seal.path.join("USAGE_POLICY")).unwrap(), TERMS);
    assert!(
        seal.path
            .join("tokenizer-compat")
            .join("tokenizer_config.json")
            .is_file()
    );
    let mut stack = vec![seal.path.clone()];
    while let Some(directory) = stack.pop() {
        for item in fs::read_dir(directory).unwrap() {
            let path = item.unwrap().path();
            assert_ne!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("py"),
                "{path:?}"
            );
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
}

fn fixture_fetch(config: &crate::Config, stage: &Path, plan: &str, offline: bool) -> Seal {
    let server = Server::new(if offline {
        Vec::new()
    } else {
        bodies().iter().map(|(_, body, _)| ranged(body)).collect()
    });
    let http = crate::http::Http::fixture(&server.origin);
    let result = fetch_in_period(
        config,
        plan,
        stage,
        &watch::WatchIo {
            now: 1_794_139_200,
            http: &http,
            base: &server.origin,
            kernel: kernel(),
            stop: None,
            segment_bytes: FETCH_SEGMENT_BYTES,
            max_segment_retries: 0,
            retry_backoff: Duration::ZERO,
        },
    )
    .unwrap();
    server.finish();
    result
}

#[test]
fn transfer_termination_worker() {
    let Some(root) = std::env::var_os("MODELPREPPER_TEST_FETCH_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let mut config = crate::Config::default_for(root.join("catalog"), root.join("models"));
    config.storage.min_free_bytes = 1024 * 1024;
    let phase = std::env::var("MODELPREPPER_TEST_FETCH_PHASE").unwrap();
    let plan = std::env::var("MODELPREPPER_TEST_FETCH_PLAN").unwrap();
    crate::fixture::TRANSFER_STOP.with(|stop| stop.set((phase, root.join("ready"))).unwrap());
    fixture_fetch(&config, &root.join("stage"), &plan, false);
    panic!("worker missed transfer stop");
}

#[test]
fn killed_fetch_reuses_charge_and_recovers_published_bytes_offline() {
    use std::process::{Child, Command};
    use std::time::Instant;
    struct Worker(Child);
    impl Drop for Worker {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    for phase in ["before_request", "body", "published"] {
        let (_dir, config, stage) = setup();
        let plan = granted(&config).plan_id;
        let root = stage.parent().unwrap();
        let mut worker = Worker(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "vault::seal::tests::transfer_termination_worker",
                    "--nocapture",
                ])
                .env("MODELPREPPER_TEST_FETCH_ROOT", root)
                .env("MODELPREPPER_TEST_FETCH_PHASE", phase)
                .env("MODELPREPPER_TEST_FETCH_PLAN", &plan)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while !root.join("ready").exists() {
            assert!(
                worker.0.try_wait().unwrap().is_none(),
                "early exit at {phase}"
            );
            assert!(Instant::now() < deadline, "worker timeout at {phase}");
            std::thread::sleep(Duration::from_millis(10));
        }
        // The network phase leaves the catalog available. Final publication
        // must exclude adoption and other writers until custody is recorded.
        if phase == "published" {
            assert_eq!(
                crate::vault::status(&config).unwrap_err().code,
                "writer_busy"
            );
        } else {
            crate::vault::status(&config).unwrap();
        }
        drop(worker);
        let offline = phase == "published";
        assert_eq!(published(&config).join(BUNDLE_NAME).is_file(), offline);
        assert_eq!(custody_count(&config), 0);
        let payload: u64 = files().iter().map(|file| file.size_bytes).sum();
        let before = crate::vault::status(&config).unwrap().payload_reads;
        assert_eq!(before.body_bytes, if offline { payload } else { 0 });
        assert_eq!(before.unfinished_attempts, u64::from(!offline));
        let seal = fixture_fetch(&config, &stage, &plan, offline);
        assert!(seal.workspace_bytes.is_none());
        assert_eq!(custody_count(&config), 1);
        assert!(!stage.join(&plan).exists());
        let after = crate::vault::status(&config).unwrap().payload_reads;
        assert_eq!(after.body_bytes, payload);
        assert_eq!(after.unfinished_attempts, before.unfinished_attempts);
        let catalog = super::super::open_catalog(&config, false).unwrap();
        let billed: i64 = catalog
            .db
            .query_row("SELECT SUM(payload_bytes) FROM period_charges", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(billed as u64, payload);
    }
}

#[cfg(target_os = "linux")]
#[path = "workspace.rs"]
mod workspace;

#[test]
fn adding_a_backup_volume_keeps_the_approved_selection_and_policy() {
    let (_dir, config, stage) = setup();
    let parent = stage.parent().unwrap();
    let path = parent.join("config.toml");
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let id = granted(&config).plan_id;
    let backup = parent.join("backup");
    fs::create_dir(&backup).unwrap();
    let preview = crate::vault::register_volume(&path, "offsite", &backup, None).unwrap();
    crate::vault::register_volume(&path, "offsite", &backup, Some(&preview.confirmation)).unwrap();
    let updated = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        updated.canonical_bytes().unwrap(),
        config.canonical_bytes().unwrap()
    );
    grant::current_grant_with(&updated, &id, kernel()).unwrap();
    let status = crate::vault::status(&updated).unwrap();
    assert_eq!(status.volumes.len(), 2);
    assert!(status.replicas.is_empty() && status.preserved.is_empty());
}

#[test]
fn window_closes_before_admission_and_between_requests_without_losing_progress() {
    let (_dir, mut config, stage) = setup();
    let proposal = granted(&config);
    config.schedule.download_window_utc = "22:00-06:00".into();
    let plan = &proposal.plan_id;
    let server = Server::new(bodies().iter().map(|(_, body, _)| ranged(body)).collect());
    let origin = server.origin.clone();
    let http = crate::http::Http::fixture(&origin);
    let io = fetch_io(&http, &origin, kernel(), None).unwrap();
    let closed = || Ok(6 * 3600);
    let denied = fetch_with_clock(
        &config,
        plan,
        &stage,
        &io,
        |_, _| true,
        closed,
        Publication::Ordinary,
    )
    .unwrap_err();
    assert_eq!(denied.code, "download_window_closed");
    assert!(!stage.join(plan).exists());
    let catalog = open_catalog(&config, false).unwrap();
    let charges: i64 = catalog
        .db
        .query_row("SELECT COUNT(*) FROM period_charges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(charges, 0);
    drop(catalog);
    let mut times = [0, 1, 6 * 3600].into_iter();
    let paused = fetch_with_clock(
        &config,
        plan,
        &stage,
        &io,
        |_, _| true,
        || Ok(times.next().unwrap()),
        Publication::Ordinary,
    )
    .unwrap_err();
    assert_eq!(paused.code, "download_window_closed");
    let session = RevisionStage::open(&stage.join(plan), &source(), &files()).unwrap();
    assert_eq!(session.committed_bytes().unwrap(), LICENSE.len() as u64);
    drop(session);
    fetch_with_clock(
        &config,
        plan,
        &stage,
        &io,
        |_, _| true,
        || Ok(22 * 3600),
        Publication::Ordinary,
    )
    .unwrap();
    assert_eq!(server.finish().len(), bodies().len());
    assert_eq!(custody_count(&config), 1);
}

#[test]
fn interrupted_large_read_retries_below_observed_capacity() {
    let mib = 1024 * 1024;
    assert_eq!(smaller_range(256 * mib, 6 * mib, mib), 3 * mib);
    assert_eq!(smaller_range(3 * mib, 1, mib), mib);
    assert_eq!(smaller_range(mib, 1, mib), mib);
    assert_eq!(smaller_range(128, 32, 128), 128);
}

#[test]
fn bundle_manifest_and_directory_guards_reject_corrupt_or_mismatched_inputs() {
    let (dir, config, _stage) = setup();
    let root = fs::canonicalize(dir.path()).unwrap();

    // directory_exists and available_space_for edge cases.
    let sub_dir = root.join("exists-dir");
    fs::create_dir_all(&sub_dir).unwrap();
    assert!(super::directory_exists(&sub_dir).unwrap());
    assert!(!super::directory_exists(&root.join("missing-dir")).unwrap());
    let plain_file = root.join("plain-file");
    fs::write(&plain_file, b"x").unwrap();
    assert_eq!(
        super::directory_exists(&plain_file).unwrap_err().code,
        "destination_conflict"
    );
    assert!(super::available_space_for(&root.join("not-created-yet")).unwrap() > 0);
    assert_eq!(
        super::available_space_for(Path::new("")).unwrap_err().code,
        "unsafe_staging_path"
    );

    // read_bundle and read_capped fail closed on missing, directory, empty, or oversized manifests.
    let missing_bundle = root.join("missing-bundle.json");
    assert!(super::read_bundle(&missing_bundle).unwrap().is_none());
    let empty_bundle = root.join("empty-bundle.json");
    fs::write(&empty_bundle, b"").unwrap();
    assert!(super::read_bundle(&empty_bundle).unwrap().is_none());
    assert_eq!(
        super::read_capped(&sub_dir, super::BUNDLE_CAP)
            .unwrap_err()
            .code,
        "not_sealed"
    );
    let too_big = root.join("too-big.json");
    fs::write(&too_big, vec![b'a'; 32]).unwrap();
    assert_eq!(
        super::read_capped(&too_big, 16).unwrap_err().code,
        "not_sealed"
    );

    // parse_published_bundle validates every structural, digest, path, and provenance constraint.
    let valid_sha256 = "11".repeat(32);
    let valid_sha512 = "22".repeat(64);
    let valid_id = "aa".repeat(32);
    let mut good_doc = serde_json::json!({
        "schema_version": 1,
        "bundle_id": valid_id,
        "source": {
            "endpoint": "https://huggingface.co",
            "repo_type": "model",
            "repo_id": "example/model",
            "requested_revision": "main",
            "resolved_revision": REVISION,
            "gated": false,
            "private": false
        },
        "profile": "publisher-safetensors-v1",
        "rights": {
            "license_id": "mit",
            "status": "matched"
        },
        "files": [{
            "path": "model.safetensors",
            "size_bytes": 7,
            "sha256": valid_sha256,
            "sha512": valid_sha512
        }],
        "excluded": [],
        "dependencies": [],
        "provenance": PROVENANCE_RANGED_HTTPS
    });
    assert!(super::parse_published_bundle(&serde_json::to_vec(&good_doc).unwrap()).is_ok());
    assert!(super::parse_published_bundle(b"{bad json").is_err());

    let mut bad = good_doc.clone();
    bad["schema_version"] = serde_json::json!(2);
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["bundle_id"] = serde_json::json!("AA".repeat(32));
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["source"]["repo_id"] = serde_json::json!("");
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["files"] = serde_json::json!([]);
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["files"][0]["path"] = serde_json::json!("../escape");
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["files"][0]["sha512"] = serde_json::json!("zz");
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["files"][0]["path"] = serde_json::json!("modelprepper-bundle.json");
    assert!(super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = good_doc.clone();
    bad["provenance"] = serde_json::json!("untrusted-origin");
    assert_eq!(
        super::parse_published_bundle(&serde_json::to_vec(&bad).unwrap())
            .unwrap_err()
            .code,
        "not_sealed"
    );

    // bundle_agrees rejects missing bundles and mismatches in id, repo, revision, len, sha256, or sha512.
    let plan_id = grant_inventory(&config, inventory());
    let catalog = crate::vault::open_catalog(&config, false).unwrap();
    let prepared = super::prepare_locked(&catalog, &config, &plan_id.plan_id, kernel()).unwrap();
    drop(catalog);
    assert_eq!(
        super::bundle_agrees(&missing_bundle, &prepared, &[])
            .unwrap_err()
            .code,
        "not_sealed"
    );

    let mismatch_path = root.join("mismatch-bundle.json");
    good_doc["bundle_id"] = serde_json::json!(prepared.plan_id);
    good_doc["files"] = serde_json::json!([]);
    fs::write(&mismatch_path, serde_json::to_vec(&good_doc).unwrap()).unwrap();
    assert_eq!(
        super::bundle_agrees(
            &mismatch_path,
            &prepared,
            &[(
                "model.safetensors".into(),
                7,
                valid_sha256.clone(),
                valid_sha512.clone()
            )]
        )
        .unwrap_err()
        .code,
        "destination_conflict"
    );

    good_doc["files"] = serde_json::json!([{
        "path": "model.safetensors",
        "size_bytes": 7,
        "sha256": valid_sha256,
        "sha512": valid_sha512
    }]);
    fs::write(&mismatch_path, serde_json::to_vec(&good_doc).unwrap()).unwrap();
    assert_eq!(
        super::bundle_agrees(
            &mismatch_path,
            &prepared,
            &[("model.safetensors".into(), 7, valid_sha256, "33".repeat(64))]
        )
        .unwrap_err()
        .code,
        "destination_conflict"
    );

    // same_set and same_hash handle length mismatch and differing algorithm/None pairs.
    let sf1 = prepared.selected.clone();
    assert!(!super::same_set(&sf1, &[]));
    assert!(!super::same_hash(&sf1[0].upstream_hash, &None));
}

#[test]
fn lineup_uses_review_decisions_and_never_replaces_a_decline() {
    use crate::vault::lineup::preview;
    let (_dir, config, _stage) = setup();
    let pinned = |repo: &str, revision: &str| {
        let mut item = inventory();
        item.source.repo_id = repo.into();
        item.source.resolved_revision = revision.into();
        item
    };
    let coder = pinned(
        "Qwen/Qwen2.5-Coder-1.5B-Instruct",
        "2e1fd397ee46e1388853d2af2c993145b0f1098a",
    );
    let saved = save_inventory(&config, coder);
    let mut oversized = pinned(
        "Qwen/Qwen3-235B-A22B-Instruct-2507",
        "ac9c66cc9b46af7306746a9250f23d47083d689e",
    );
    oversized.files[0].size_bytes = crate::buffers::MAX_SINGLE_GET_BYTES + 1;
    save_inventory(&config, oversized);
    let big = pinned(
        "Qwen/Qwen4-35B-A3B",
        "c93e56b88723044caa5fb44d752795e41f7a0cc8",
    );
    let prior = grant_inventory(&config, big);
    let mut blocked = pinned(
        "openai/whisper-small",
        "973afd24965f72e36ca33b3055d56a652f456b4d",
    );
    blocked.license.status = EvidenceStatus::Unreviewed;
    save_inventory(&config, blocked);
    save(&config);
    let read = |config: &crate::Config| {
        let report = preview(
            config,
            Some(24_000_000_000),
            Some(20_000_000_000),
            true,
            true,
        )
        .unwrap();
        let text = report.render();
        assert!(text.contains("Offline lineup"));
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["transfer_authorized"], false);
        json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["repo"].as_str().unwrap().to_owned(), e.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let rows = read(&config);
    for repo in [
        "Qwen/Qwen3-235B-A22B-Instruct-2507",
        "deepseek-ai/DeepSeek-V4.1-Flash-1214",
    ] {
        assert_eq!(rows[repo]["disposition"], "above_transfer_file_limit");
        assert_eq!(rows[repo]["included"], false);
    }
    let coder = &rows["Qwen/Qwen2.5-Coder-1.5B-Instruct"];
    assert_eq!(coder["plan_id"], saved.plan_id);
    assert_eq!(coder["bytes"], saved.review.payload_bytes);
    assert_eq!(coder["included"], true);
    assert_eq!(rows["openai/whisper-small"]["disposition"], "blocked");
    assert_eq!(
        rows["Qwen/Qwen4-35B-A3B"]["disposition"],
        "previously_approved"
    );
    assert_eq!(rows["Qwen/Qwen4-35B-A3B"]["plan_id"], prior.plan_id);
    let mut changed = config.clone();
    changed.storage.min_free_bytes += 1;
    assert_eq!(
        read(&changed)["Qwen/Qwen2.5-Coder-1.5B-Instruct"]["disposition"],
        "needs_review"
    );
    super::super::decide(&config, &saved.plan_id, Decision::Rejected).unwrap();
    for state in [&config, &changed] {
        let rows = read(state);
        let coder = &rows["Qwen/Qwen2.5-Coder-1.5B-Instruct"];
        assert_eq!(coder["disposition"], "declined");
        assert_eq!(coder["included"], false);
    }

    // Null metadata on an unrelated proposal row does not break lineup.
    let catalog = open_catalog(&config, false).unwrap();
    catalog
        .db
        .execute(
            "INSERT INTO proposals (id, created_at, decision, observed_available_bytes, document) VALUES (?1, 1, 'pending', '100', '{}')",
            rusqlite::params!["e".repeat(64)],
        )
        .unwrap();
    drop(catalog);
    let rows_after_null = read(&config);
    assert_eq!(
        rows_after_null["Qwen/Qwen4-35B-A3B"]["disposition"],
        "previously_approved"
    );

    // An older rejected proposal never overrides a newer approved proposal for the same selection.
    let newer = grant_inventory(
        &changed,
        pinned(
            "Qwen/Qwen2.5-Coder-1.5B-Instruct",
            "2e1fd397ee46e1388853d2af2c993145b0f1098a",
        ),
    );
    assert_ne!(newer.plan_id, saved.plan_id);
    let catalog = open_catalog(&changed, false).unwrap();
    catalog
        .db
        .execute(
            "UPDATE proposals SET created_at = created_at + 100 WHERE id = ?1",
            rusqlite::params![newer.plan_id],
        )
        .unwrap();
    drop(catalog);
    let coder_after = &read(&changed)["Qwen/Qwen2.5-Coder-1.5B-Instruct"];
    assert_eq!(coder_after["disposition"], "previously_approved");
    assert_eq!(coder_after["plan_id"], newer.plan_id);
}

#[test]
fn fetch_retries_429_and_503_preserves_stage_on_exhaustion_and_classifies_416() {
    let (_dir, config, stage) = setup();
    let proposal = granted(&config);
    let license_len = LICENSE.len();
    // LICENSE returns 429 (with RateLimit t=2), then 503, then 206; remaining 4 files return 206.
    let mut responses = vec![
        response(429, "RateLimit: \"api\";r=0;t=2\r\n", b"limited"),
        response(503, "Retry-After: 1\r\n", b"busy"),
        ranged(LICENSE),
    ];
    for (_, body, _) in bodies().into_iter().skip(1) {
        responses.push(ranged(body));
    }
    let server = Server::new(responses);
    let http = crate::http::Http::fixture(&server.origin);
    let io = watch::WatchIo {
        now: 1_700_000_000,
        http: &http,
        base: &server.origin,
        kernel: kernel(),
        stop: None,
        segment_bytes: 1024 * 1024,
        max_segment_retries: 3,
        retry_backoff: std::time::Duration::ZERO,
    };
    let sealed = fetch_in_period(&config, &proposal.plan_id, &stage, &io).unwrap();
    assert_eq!(sealed.status, "sealed");
    let _ = server.finish();

    // Persistent 429 returns source_rate_limited with retry_after_seconds and keeps stage.
    let (_dir2, config2, stage2) = setup();
    let proposal2 = granted(&config2);
    let server2 = Server::new(vec![
        response(429, "RateLimit: \"api\";r=0;t=7\r\n", b"limited"),
        response(429, "RateLimit: \"api\";r=0;t=7\r\n", b"limited"),
    ]);
    let http2 = crate::http::Http::fixture(&server2.origin);
    let io2 = watch::WatchIo {
        now: 1_700_000_000,
        http: &http2,
        base: &server2.origin,
        kernel: kernel(),
        stop: None,
        segment_bytes: license_len as u64,
        max_segment_retries: 1,
        retry_backoff: std::time::Duration::ZERO,
    };
    let err = fetch_in_period(&config2, &proposal2.plan_id, &stage2, &io2).unwrap_err();
    assert_eq!(err.code, "source_rate_limited");
    assert_eq!(err.retry_after_seconds, Some(7));
    assert!(stage2.join(&proposal2.plan_id).exists());
    let _ = server2.finish();

    // Ranged 416 classifies as range_rejected instead of range_not_honored.
    let (_dir3, config3, stage3) = setup();
    let proposal3 = granted(&config3);
    let server3 = Server::new(vec![response(416, "", b"bad range")]);
    let http3 = crate::http::Http::fixture(&server3.origin);
    let io3 = watch::WatchIo {
        now: 1_700_000_000,
        http: &http3,
        base: &server3.origin,
        kernel: kernel(),
        stop: None,
        segment_bytes: license_len as u64,
        max_segment_retries: 0,
        retry_backoff: std::time::Duration::ZERO,
    };
    let err3 = fetch_in_period(&config3, &proposal3.plan_id, &stage3, &io3).unwrap_err();
    assert_eq!(err3.code, "range_rejected");
    let _ = server3.finish();
}

#[test]
fn fetch_seeds_unchanged_files_from_verified_custody_and_falls_back_on_corruption() {
    let (_dir, config, stage) = setup();
    let first_prop = granted(&config);
    let first_server = Server::new(bodies().into_iter().map(|(_, b, _)| ranged(b)).collect());
    let http = crate::http::Http::fixture(&first_server.origin);
    let io = watch::WatchIo {
        now: 1_700_000_000,
        http: &http,
        base: &first_server.origin,
        kernel: kernel(),
        stop: None,
        segment_bytes: 1024 * 1024,
        max_segment_retries: 1,
        retry_backoff: std::time::Duration::ZERO,
    };
    let first_seal = fetch_in_period(&config, &first_prop.plan_id, &stage, &io).unwrap();
    let _ = first_server.finish();

    // Create a second revision where only README.md is added and all 5 existing files match custody.
    const REV2: &str = "abcdef0123456789abcdef0123456789abcdef01";
    const README: &[u8] = b"Updated notes for revision 2.\n";
    let mut inv2 = inventory();
    inv2.source.resolved_revision = REV2.into();
    inv2.files.push(SourceFile {
        path: "README.md".into(),
        size_bytes: README.len() as u64,
        upstream_hash: Some(UpstreamHash {
            algorithm: HashAlgorithm::Sha256,
            value: digest(README),
        }),
        role: Role::Documentation,
        required: false,
    });
    let second_prop = grant_inventory(&config, inv2);
    // Only the new README.md should be fetched over HTTP; all 5 unchanged files are seeded locally.
    let second_server = Server::new(vec![ranged(README)]);
    let http2 = crate::http::Http::fixture(&second_server.origin);
    let io2 = watch::WatchIo {
        now: 1_700_000_100,
        http: &http2,
        base: &second_server.origin,
        kernel: kernel(),
        stop: None,
        segment_bytes: 1024 * 1024,
        max_segment_retries: 1,
        retry_backoff: std::time::Duration::ZERO,
    };
    let second_seal = fetch_in_period(&config, &second_prop.plan_id, &stage, &io2).unwrap();
    assert_eq!(second_seal.seeded_files, 5);
    assert!(second_seal.seeded_bytes > 0);
    let reqs = second_server.finish();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].contains("README.md"));

    // Deleting the first seal leaves the second seal completely self-contained.
    fs::remove_dir_all(&first_seal.path).unwrap();
    let verified = super::super::verify_sealed(&config, &second_prop.plan_id).unwrap();
    assert!(verified.matched);

    // Tamper with one file in the surviving seal; a third revision must reject seeding it
    // and fetch that file over HTTP instead.
    let weight_path = second_seal.path.join("model.safetensors");
    let orig_weight = fs::read(&weight_path).unwrap();
    let mut bad_weight = orig_weight.clone();
    bad_weight[0] ^= 0xff;
    fs::write(&weight_path, &bad_weight).unwrap();

    const REV3: &str = "1111111122222222333333334444444455555555";
    let mut inv3 = inventory();
    inv3.source.resolved_revision = REV3.into();
    let third_prop = grant_inventory(&config, inv3);
    let third_server = Server::new(vec![ranged(&orig_weight)]);
    let http3 = crate::http::Http::fixture(&third_server.origin);
    let io3 = watch::WatchIo {
        now: 1_700_000_200,
        http: &http3,
        base: &third_server.origin,
        kernel: kernel(),
        stop: None,
        segment_bytes: 1024 * 1024,
        max_segment_retries: 1,
        retry_backoff: std::time::Duration::ZERO,
    };
    let third_seal = fetch_in_period(&config, &third_prop.plan_id, &stage, &io3).unwrap();
    assert_eq!(third_seal.seeded_files, 4);
    let reqs3 = third_server.finish();
    assert_eq!(reqs3.len(), 1);
    assert!(reqs3[0].contains("model.safetensors"));
}

#[test]
fn copy_verified_preserves_independent_stage_inode_and_rejects_size_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let from = root.join("source.bin");
    let to = root.join("dest.bin");
    let payload = b"independent-cow-friendly-copy-bytes";
    fs::write(&from, payload).unwrap();
    let sha = crate::integrity::hex(&<sha2::Sha256 as sha2::Digest>::digest(payload));
    let file = SourceFile {
        path: "source.bin".into(),
        size_bytes: payload.len() as u64,
        upstream_hash: Some(crate::inventory::UpstreamHash {
            algorithm: crate::inventory::HashAlgorithm::Sha256,
            value: sha.clone(),
        }),
        role: crate::inventory::Role::Weight,
        required: true,
    };
    let (got256, got512) = super::copy_verified(&from, &to, &file).unwrap();
    assert_eq!(got256, sha);
    assert_eq!(got512.len(), 128);
    // Overwriting the destination copy in place must never corrupt staging bytes.
    fs::write(&to, vec![0u8; payload.len()]).unwrap();
    assert_eq!(fs::read(&from).unwrap(), payload);
    // Re-running copy_verified restores the clean bytes from staging.
    let (retry256, _) = super::copy_verified(&from, &to, &file).unwrap();
    assert_eq!(retry256, sha);
    assert_eq!(fs::read(&to).unwrap(), payload);

    // Mismatched source size fails cleanly without leaving a partial file.
    let short_file = SourceFile {
        size_bytes: payload.len() as u64 + 4,
        ..file
    };
    let bad_to = root.join("short.bin");
    assert_eq!(
        super::copy_verified(&from, &bad_to, &short_file)
            .unwrap_err()
            .code,
        "hash_mismatch"
    );
    assert!(!bad_to.exists());
}

#[test]
fn keep_publishes_its_pin_before_catalog_and_rebuilds_offline() {
    let (_dir, config, stage) = setup();
    let plan = granted(&config).plan_id;
    let server = Server::new(bodies().iter().map(|(_, body, _)| ranged(body)).collect());
    let http = crate::http::Http::fixture(&server.origin);
    let io = fetch_io(
        &http,
        &server.origin,
        kernel(),
        Some(SealStop::BeforeCatalog),
    )
    .unwrap();
    let interrupted = fetch_with_clock(
        &config,
        &plan,
        &stage,
        &io,
        |_, _| true,
        watch::unix_now,
        Publication::Keep,
    );
    assert_eq!(interrupted.unwrap_err().code, "seal_interrupted");
    assert_eq!(server.finish().len(), bodies().len());
    assert_eq!(custody_count(&config), 0);
    let folder = published(&config);
    let sidecar = protect::read_sidecar(&folder, &plan).unwrap().unwrap();
    assert_eq!(sidecar.plan_id, plan);
    assert_eq!(sidecar.reason, "");
    fs::remove_file(config.catalog_path.join("catalog.sqlite3")).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(config.catalog_path.join(format!("catalog.sqlite3{suffix}")));
    }
    crate::vault::rebuild(&config).unwrap();
    assert_eq!(custody_count(&config), 1);
    let pins = protect::protected_plans(&config).unwrap().protected;
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].plan_id, plan);
}

#[test]
fn keep_pin_and_custody_rollback_together_and_owner_unpin_wins() {
    let (_dir, config, stage) = setup();
    let plan = granted(&config).plan_id;
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&plan), &files());
    let publish = |mode| copy_and_publish(&config, &plan, kernel(), &session, None, mode);
    let sql = |statement| {
        open_catalog(&config, false)
            .unwrap()
            .db
            .execute_batch(statement)
            .unwrap();
    };
    sql(
        "CREATE TRIGGER interrupt_pin BEFORE INSERT ON protected_plans
        BEGIN SELECT RAISE(ABORT, 'interrupted pin'); END;",
    );
    assert!(publish(Publication::Keep).is_err());
    assert_eq!(custody_count(&config), 0);
    assert!(
        protect::protected_plans(&config)
            .unwrap()
            .protected
            .is_empty()
    );
    let folder = published(&config);
    let original = protect::read_sidecar(&folder, &plan).unwrap().unwrap();
    sql("DROP TRIGGER interrupt_pin;");
    // A manual retry recovers the pin of a completed publication.
    publish(Publication::Ordinary).unwrap();
    assert_eq!(custody_count(&config), 1);
    let recorded = protect::load_sidecar_for(&open_catalog(&config, false).unwrap().db, &plan)
        .unwrap()
        .unwrap();
    assert_eq!(recorded, original);
    protect::unprotect_plan(&config, &plan).unwrap();
    assert_eq!(
        publish(Publication::Keep).unwrap_err().code,
        "already_preserved"
    );
    publish(Publication::Ordinary).unwrap();
    assert!(
        protect::protected_plans(&config)
            .unwrap()
            .protected
            .is_empty()
    );
    assert!(protect::read_sidecar(&folder, &plan).unwrap().is_none());
}

#[test]
fn keep_retry_only_accepts_matching_staged_pin_in_automatic_mode() {
    let (_dir, config, stage) = setup();
    let plan = granted(&config).plan_id;
    fs::create_dir_all(&stage).unwrap();
    let session = stage_all(&stage.join(&plan), &files());
    let publish = |mode, stop| copy_and_publish(&config, &plan, kernel(), &session, stop, mode);
    let prepared = prepare(&config, &plan, kernel()).unwrap();
    let scratch = prepared.copy_root.parent().unwrap();
    fs::create_dir_all(scratch).unwrap();
    let temporary = format!(".modelprepper-protected.tmp-{}", uuid::Uuid::new_v4());
    let residue = scratch.join(&temporary);
    fs::write(&residue, b"interrupted").unwrap();
    assert_eq!(
        publish(Publication::Keep, Some(SealStop::BeforeRename))
            .unwrap_err()
            .code,
        "seal_interrupted"
    );
    let pin = prepared.copy_root.join(protect::SIDECAR_NAME);
    let saved = fs::read(&pin).unwrap();
    assert_eq!(
        publish(Publication::Ordinary, None).unwrap_err().code,
        "unexpected_staging_file"
    );
    fs::write(&pin, b"invalid").unwrap();
    assert_eq!(
        publish(Publication::Keep, None).unwrap_err().code,
        "unexpected_staging_file"
    );
    assert_eq!(fs::read(&pin).unwrap(), b"invalid");
    assert_eq!(custody_count(&config), 0);
    fs::write(&pin, &saved).unwrap();
    let seal = publish(Publication::Keep, None).unwrap();
    assert_eq!(fs::read(residue).unwrap(), b"interrupted");
    assert!(!seal.path.join(temporary).exists());
    assert_eq!(
        fs::read(seal.path.join(protect::SIDECAR_NAME)).unwrap(),
        saved
    );
    assert_eq!(
        protect::protected_plans(&config).unwrap().protected.len(),
        1
    );
}
