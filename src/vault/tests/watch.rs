use super::*;
use crate::{
    fixture::{Server, response},
    hub::{CapturedEvidence, Resolution},
    inventory::{
        EvidenceStatus, HashAlgorithm, Inventory, LicenseEvidence, Role, SourceFile, UpstreamHash,
    },
    plan::digest,
    transfer::KernelSocketBuffers,
    vault::initialize,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const NOW: u64 = 1_794_139_200;
const WEEK: &str = "2026-11-02";
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const NEXT: &str = "fedcba98fedcba98fedcba98fedcba98fedcba98";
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
    initialize(&config).unwrap();
    (dir, config, root.join("stage"))
}

fn kernel() -> KernelSocketBuffers {
    KernelSocketBuffers {
        receive_bytes: 16_384,
        send_bytes: 32_768,
    }
}

fn watch(repo: &str) -> crate::config::Watch {
    crate::config::Watch {
        source: "huggingface".into(),
        repo_type: "model".into(),
        repo_id: repo.into(),
        revision: "main".into(),
        update_policy: "propose".into(),
        profile: None,
        select: Vec::new(),
    }
}

fn source(revision: &str) -> crate::inventory::Source {
    crate::inventory::Source {
        endpoint: "https://huggingface.co".into(),
        repo_type: "model".into(),
        repo_id: "example/model".into(),
        requested_revision: "main".into(),
        resolved_revision: revision.into(),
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

fn inventory(revision: &str) -> Inventory {
    Inventory {
        schema_version: 1,
        source: source(revision),
        complete: true,
        layout: "transformers-safetensors-v1".into(),
        license: LicenseEvidence {
            license_id: "mit".into(),
            status: EvidenceStatus::Matched,
            paths: vec!["LICENSE".into()],
        },
        files: bodies()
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
            .collect(),
        base: None,
        tokenizer_directory: None,
    }
}

fn resolution(revision: &str) -> Resolution {
    resolution_for("example/model", revision)
}

fn resolution_for(repo: &str, revision: &str) -> Resolution {
    let mut inv = inventory(revision);
    inv.source.repo_id = repo.into();
    Resolution {
        schema_version: 1,
        mode: "resolved_inventory",
        transfer_authorized: false,
        terms_not_captured: Vec::new(),
        hub_repo_id: None,
        hub_created_at: None,
        inventory: inv,
        evidence: vec![CapturedEvidence {
            path: "LICENSE".into(),
            sha256: digest(LICENSE),
            text: String::from_utf8(LICENSE.to_vec()).unwrap(),
        }],
    }
}

fn closed() -> crate::http::Http {
    crate::http::Http::fixture("http://127.0.0.1:1")
}

fn io<'a>(
    http: &'a crate::http::Http,
    base: &'a str,
    now: u64,
    stop: Option<crate::vault::SealStop>,
) -> WatchIo<'a> {
    WatchIo {
        now,
        http,
        base,
        kernel: kernel(),
        stop,
        segment_bytes: seal::FETCH_SEGMENT_BYTES,
        max_segment_retries: 0,
        retry_backoff: Duration::ZERO,
    }
}

fn ranged(body: &[u8]) -> Vec<u8> {
    let headers = format!(
        "Content-Range: bytes 0-{}/{}\r\n",
        body.len() - 1,
        body.len()
    );
    response(206, &headers, body)
}

fn responses() -> Vec<Vec<u8>> {
    bodies()
        .into_iter()
        .map(|(_, body, _)| ranged(body))
        .collect()
}

fn count(config: &crate::Config, sql: &str) -> i64 {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog.db.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn seed_charge(config: &crate::Config, period: &str, plan: &str, bytes: i64) {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog
        .db
        .execute(
            "INSERT INTO period_charges (period_start, plan_id, payload_bytes) VALUES (?1,?2,?3)",
            rusqlite::params![period, plan, bytes],
        )
        .unwrap();
}

fn reserved(config: &crate::Config, plan: &str) -> PathBuf {
    config.volumes[0]
        .path
        .join(".modelprepper-adopt")
        .join(format!("{plan}.reservation.json"))
}

fn published(config: &crate::Config, revision: &str) -> PathBuf {
    let names: Vec<&str> = bodies().into_iter().map(|(name, _, _)| name).collect();
    let selection = super::super::adoption::selection_id("transformers-safetensors-v1", &names);
    super::super::adoption::selection_publish_dir(
        &config.volumes[0].path,
        "example/model",
        revision,
        &selection,
    )
}

fn assert_closed(report: &WatchReport) {
    assert_eq!(report.schema_version, 1);
    assert!(matches!(report.status, "watched" | "watch_failed"));
    assert!(!report.transfer_authorized);
    assert_eq!(report.workspace_bytes, None);
}

fn grant(config: &crate::Config, plan: &str) {
    super::super::grant::record_grant_with(config, plan, kernel()).unwrap();
}

#[test]
fn an_empty_list_names_the_week_and_does_not_resolve_or_require_a_stage() {
    let (_dir, config, _stage) = setup();
    let mut called = false;
    let http = closed();
    let report = run_with(
        &config,
        Path::new("relative"),
        |_, _| {
            called = true;
            Err(Error::new("revision_not_found", "absent"))
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(!called);
    assert_closed(&report);
    assert_eq!(report.period_start, WEEK);
    assert_eq!(report.charged_bytes, 0);
    assert!(report.entries.is_empty());

    let far = run_with(
        &config,
        Path::new("relative"),
        |_, _| unreachable!("empty list"),
        &io(&http, "http://127.0.0.1:1", u64::MAX, None),
    )
    .unwrap();
    assert_eq!(far.charged_bytes, 0);
    assert!(far.period_start.len() >= 10);
}

#[test]
fn weeks_start_on_monday_including_dates_before_the_epoch() {
    assert_eq!(week_start(1_794_139_200), "2026-11-02");
    assert_eq!(week_start(0), "1969-12-29");
    assert_eq!(week_start(345_600), "1970-01-05");
    assert_eq!(week_start(5_184_000), "1970-03-02");
    let ancient = week_start(-800_000 * 86_400);
    assert!(ancient.contains('-'), "{ancient}");
}

#[test]
fn a_bad_stage_fails_before_any_watch_is_resolved() {
    let (_dir, mut config, _stage) = setup();
    config.watches = vec![watch("example/model")];
    let mut called = false;
    let http = closed();
    let error = run_with(
        &config,
        Path::new("relative"),
        |_, _| {
            called = true;
            Ok(resolution(REVISION))
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap_err();
    assert!(!called);
    assert_eq!(error.code, "unsafe_staging_path");
}

#[test]
fn a_missing_destination_fails_closed_before_a_fetch() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let marker = config.volumes[0].path.join(".modelprepper-volume.json");
    fs::remove_file(&marker).unwrap();
    let http = closed();
    let error = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap_err();
    assert_eq!(error.code, "volume_unavailable");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM proposals"), 0);
}

#[test]
fn source_failures_stay_on_one_entry_and_an_unknown_code_aborts() {
    let (_dir, mut config, stage) = setup();
    let cases = [
        ("example/missing", "revision_not_found", "source_missing"),
        (
            "example/private",
            "repository_not_found_or_private",
            "access_failed",
        ),
        ("example/gated", "access_restricted", "access_failed"),
        ("example/status", "source_status", "access_failed"),
        ("example/metadata", "invalid_source_metadata", "partial"),
        ("example/identity", "source_identity_changed", "partial"),
        ("example/layout", "invalid_layout", "partial"),
        ("example/license", "invalid_license_encoding", "partial"),
    ];
    config.watches = cases.iter().map(|(repo, _, _)| watch(repo)).collect();
    let http = closed();
    let report = run_with(
        &config,
        &stage,
        |repo, revision| {
            assert_eq!(revision, "main");
            let code = cases.iter().find(|(name, _, _)| *name == repo).unwrap().1;
            Err(Error::new(code, format!("{repo} failed")))
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_closed(&report);
    assert!(!report.ok);
    assert_eq!(report.status, "watch_failed");
    assert_eq!(serde_json::to_value(&report).unwrap()["ok"], false);
    assert_eq!(report.entries.len(), cases.len());
    for (entry, (repo, _, action)) in report.entries.iter().zip(cases) {
        assert_eq!(entry.repo_id, repo);
        assert_eq!(entry.action, action);
        assert_eq!(entry.resolved_revision, None);
        assert_eq!(entry.plan_id, None);
        assert!(entry.detail.contains(repo));
    }
    assert_eq!(count(&config, "SELECT COUNT(*) FROM proposals"), 0);

    config.watches = vec![watch("example/model"), watch("example/other")];
    let mut second = false;
    let error = run_with(
        &config,
        &stage,
        |repo, _| {
            if repo == "example/other" {
                second = true;
            }
            Err(Error::new("destination_changed", "the source moved"))
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap_err();
    assert_eq!(error.code, "destination_changed");
    assert!(!second);
}

#[test]
fn an_incomplete_listing_is_not_saved_and_a_missing_grant_does_not_fetch() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let report = run_with(
        &config,
        &stage,
        |_, _| {
            let mut partial = resolution(REVISION);
            partial.inventory.complete = false;
            Ok(partial)
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(report.entries[0].action, "partial");
    assert_eq!(report.entries[0].plan_id, None);
    assert_eq!(
        report.entries[0].resolved_revision.as_deref(),
        Some(REVISION)
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM proposals"), 0);

    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_closed(&proposed);
    assert!(proposed.ok);
    assert_eq!(proposed.entries[0].action, "proposed");
    assert!(proposed.entries[0].plan_id.is_some());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM period_charges"), 0);
    assert!(!published(&config, REVISION).exists());
}

#[test]
fn a_changed_kernel_drops_the_grant_and_still_does_not_fetch() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);
    let mut dropped = io(&http, "http://127.0.0.1:1", NOW, None);
    dropped.kernel.receive_bytes = 1;
    let report = run_with(&config, &stage, |_, _| Ok(resolution(REVISION)), &dropped).unwrap();
    assert_eq!(report.entries[0].action, "proposed");
    assert_eq!(report.entries[0].plan_id.as_deref(), Some(plan.as_str()));
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
}

#[test]
fn a_grant_fetches_once_keeps_the_older_revision_and_leaves_a_deleted_source() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model"), watch("example/other")];
    let http = closed();
    let proposed = run_with(
        &config,
        &stage,
        |repo, _| {
            if repo == "example/other" {
                Err(Error::new("access_restricted", "gated"))
            } else {
                Ok(resolution(REVISION))
            }
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(proposed.entries[0].action, "proposed");
    assert_eq!(proposed.entries[1].action, "access_failed");
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);

    let server = Server::new(responses());
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let fetched = run_with(
        &config,
        &stage,
        |repo, _| {
            if repo == "example/other" {
                Err(Error::new("revision_not_found", "removed"))
            } else {
                Ok(resolution(REVISION))
            }
        },
        &io(&live, &origin, NOW, None),
    )
    .unwrap();
    assert_eq!(
        fetched.entries[0].action, "fetched",
        "{}",
        fetched.entries[0].detail
    );
    assert_eq!(server.finish().len(), 5);
    assert_closed(&fetched);
    assert_eq!(fetched.period_start, WEEK);
    assert_eq!(fetched.entries[0].action, "fetched");
    assert_eq!(fetched.entries[0].plan_id.as_deref(), Some(plan.as_str()));
    assert_eq!(fetched.entries[1].action, "source_missing");
    assert!(fetched.charged_bytes > 0);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM period_charges"), 1);
    assert!(
        published(&config, REVISION)
            .join("modelprepper-bundle.json")
            .is_file()
    );
    assert!(!reserved(&config, &plan).exists());

    let mut repeat = io(&http, "http://127.0.0.1:1", NOW, None);
    repeat.kernel.receive_bytes = 1;
    let again = run_with(
        &config,
        &stage,
        |repo, _| {
            if repo == "example/other" {
                Err(Error::new("revision_not_found", "removed"))
            } else {
                Ok(resolution(REVISION))
            }
        },
        &repeat,
    )
    .unwrap();
    assert_eq!(again.entries[0].action, "unchanged");
    assert_eq!(again.charged_bytes, fetched.charged_bytes);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 1);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);

    let proposed_next = run_with(
        &config,
        &stage,
        |repo, _| {
            if repo == "example/other" {
                Err(Error::new("revision_not_found", "removed"))
            } else {
                Ok(resolution(NEXT))
            }
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let next_plan = proposed_next.entries[0].plan_id.clone().unwrap();
    assert_ne!(next_plan, plan);
    assert_eq!(proposed_next.entries[0].action, "proposed");
    assert!(published(&config, REVISION).is_dir());
    grant(&config, &next_plan);
    // Stage is scoped per plan and removed after seal, so the second revision
    // proceeds without manually deleting the stage directory.
    assert!(!stage.join(&plan).exists());
    // Unchanged files from the prior sealed revision are seeded from verified custody.
    let server = Server::new(vec![]);
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let second = run_with(
        &config,
        &stage,
        |repo, _| {
            if repo == "example/other" {
                Err(Error::new("revision_not_found", "removed"))
            } else {
                Ok(resolution(NEXT))
            }
        },
        &io(&live, &origin, NOW, None),
    )
    .unwrap();
    assert_eq!(server.finish().len(), 0);
    assert_eq!(second.entries[0].action, "fetched");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 2);
    assert!(published(&config, REVISION).is_dir());
    assert!(published(&config, NEXT).is_dir());

    let missing = run_with(
        &config,
        &stage,
        |_, _| {
            Err(Error::new(
                "revision_not_found",
                "publisher removed the commit",
            ))
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(
        missing
            .entries
            .iter()
            .all(|entry| entry.action == "source_missing")
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 2);
    assert!(published(&config, REVISION).is_dir());
    assert!(published(&config, NEXT).is_dir());
}

#[test]
fn the_weekly_ceiling_pauses_until_the_next_week_and_a_full_ledger_does_not_fetch() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    let payload = crate::vault::show_proposal(&config, &plan)
        .unwrap()
        .review
        .payload_bytes;
    assert!(payload > 0);
    grant(&config, &plan);
    seed_charge(
        &config,
        WEEK,
        &"ab".repeat(32),
        i64::try_from(config.transfer.max_transfer_bytes_per_period - 1).unwrap(),
    );
    let paused = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(paused.ok);
    assert_eq!(paused.entries[0].action, "paused");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    let existing = "ab".repeat(32);
    let reserved = config.transfer.max_transfer_bytes_per_period - 1;
    assert!(reserve_charge(&config, WEEK, &existing, reserved, reserved).unwrap());
    assert!(!reserve_charge(&config, WEEK, &existing, reserved, reserved - 1).unwrap());
    assert_eq!(
        reserve_charge(&config, WEEK, &existing, 1, reserved)
            .unwrap_err()
            .code,
        "period_charge_changed"
    );
    assert!(!published(&config, REVISION).exists());

    let later = NOW + 7 * 86_400;
    let server = Server::new(responses());
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let fetched = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&live, &origin, later, None),
    )
    .unwrap();
    assert_eq!(
        fetched.entries[0].action, "fetched",
        "{}",
        fetched.entries[0].detail
    );
    assert_eq!(server.finish().len(), 5);
    assert_eq!(fetched.period_start, "2026-11-09");
    assert_eq!(fetched.entries[0].action, "fetched");
    assert_eq!(fetched.charged_bytes, payload);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);

    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);
    seed_charge(&config, WEEK, &"cd".repeat(32), i64::MAX);
    let paused = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(paused.ok);
    assert_eq!(paused.entries[0].action, "paused");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    assert!(charge_fits(1, 1, 2).unwrap());
    assert!(!charge_fits(2, 1, 2).unwrap());
    assert_eq!(
        charge_fits(u64::MAX, 1, u64::MAX).unwrap_err().code,
        "size_overflow"
    );
    assert_eq!(
        reserve_charge(&config, WEEK, &"ef".repeat(32), u64::MAX, u64::MAX)
            .unwrap_err()
            .code,
        "size_overflow"
    );
}

#[test]
fn an_interrupted_seal_resumes_without_a_second_charge_or_an_approval() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);
    let server = Server::new(responses());
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let interrupted = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(
            &live,
            &origin,
            NOW,
            Some(crate::vault::SealStop::BeforeCatalog),
        ),
    )
    .unwrap();
    assert_eq!(
        interrupted.entries[0].action, "fetch_failed",
        "{}",
        interrupted.entries[0].detail
    );
    assert_eq!(server.finish().len(), 5);
    assert!(!interrupted.ok);
    assert_eq!(interrupted.entries[0].action, "fetch_failed");
    assert!(interrupted.entries[0].detail.contains("catalog"));
    assert!(interrupted.charged_bytes > 0);
    assert!(reserved(&config, &plan).is_file());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    assert!(
        published(&config, REVISION)
            .join("modelprepper-bundle.json")
            .is_file()
    );

    let resumed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(resumed.entries[0].action, "fetched");
    assert_eq!(resumed.charged_bytes, interrupted.charged_bytes);
    assert!(!reserved(&config, &plan).exists());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM period_charges"), 1);

    let later = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW + 7 * 86_400, None),
    )
    .unwrap();
    assert_eq!(later.entries[0].action, "unchanged");
    assert_eq!(later.period_start, "2026-11-09");
    assert_eq!(later.charged_bytes, 0);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM period_charges"), 1);

    assert_eq!(
        crate::vault::show_proposal(&config, &plan)
            .unwrap()
            .decision,
        crate::vault::Decision::Approved
    );
}

#[test]
fn text_names_each_action_and_points_at_the_next_step() {
    let empty = WatchReport {
        schema_version: 1,
        ok: true,
        status: "watched",
        period_start: WEEK.into(),
        charged_bytes: 0,
        transfer_authorized: false,
        workspace_bytes: None,
        entries: Vec::new(),
    };
    let plain = crate::present::render_watch(&empty, false, 80);
    assert!(plain.contains("watched"));
    assert!(plain.contains("nothing fetched"));
    assert!(plain.contains("next: modelprepper status"));
    assert!(!plain.contains('\u{1b}'));
    let narrow = crate::present::render_watch(&empty, true, 20);
    assert!(narrow.contains('\u{1b}'));
    for line in narrow.lines() {
        let visible = line
            .replace("\u{1b}[32m", "")
            .replace("\u{1b}[36m", "")
            .replace("\u{1b}[0m", "");
        assert!(visible.chars().count() <= 20, "{visible}");
    }

    let rich = WatchReport {
        ok: false,
        status: "watch_failed",
        entries: vec![
            WatchEntry {
                repo_id: "example/model".into(),
                requested_revision: "main".into(),
                resolved_revision: Some(REVISION.into()),
                plan_id: Some("abcdef0123456789".repeat(4)),
                action: "fetched",
                detail: "sealed inside the current grant".into(),
                upstream_event: None,
                protected_copies: None,
                files_profile: None,
                selection: Vec::new(),
            },
            WatchEntry {
                repo_id: "example/other".into(),
                requested_revision: "main".into(),
                resolved_revision: None,
                plan_id: None,
                action: "source_missing",
                detail: "removed".into(),
                upstream_event: None,
                protected_copies: None,
                files_profile: None,
                selection: Vec::new(),
            },
        ],
        ..empty
    };
    let text = crate::present::render_watch(&rich, true, 80);
    assert!(text.contains("watch_failed"));
    assert!(text.contains("removed"));
    assert!(text.contains("\u{1b}[31m"));
    assert!(text.contains("2 entries"));
    assert!(text.contains("fetched"));
    assert!(text.contains("example/model"));
    assert!(text.contains("01234567"));
    assert!(text.contains("abcdef01"));
    assert!(text.contains("source_missing"));
    assert!(text.contains("no plan"));
    assert!(text.contains("modelprepper status --config"));
    let mut proposed = rich;
    proposed.entries[0].action = "proposed";
    let hint = crate::present::render_watch(&proposed, false, 80);
    assert!(
        hint.contains("next: modelprepper decide --config <file> --plan <id> --decision approve"),
        "{hint}"
    );
    let one = WatchReport {
        schema_version: 1,
        ok: false,
        status: "watch_failed",
        period_start: WEEK.into(),
        charged_bytes: 0,
        transfer_authorized: false,
        workspace_bytes: None,
        entries: vec![WatchEntry {
            repo_id: "example/other".into(),
            requested_revision: "main".into(),
            resolved_revision: None,
            plan_id: None,
            action: "source_missing",
            detail: "removed".into(),
            upstream_event: None,
            protected_copies: None,
            files_profile: None,
            selection: Vec::new(),
        }],
    };
    let singular = crate::present::render_watch(&one, false, 80);
    assert!(singular.contains("1 entry"));
    assert!(singular.contains("no plan"));
    assert!(!singular.contains("1 entries"));
    let mut hostile = one;
    hostile.entries[0].detail = "hidden\u{1b}[2J\nforged\u{202e}".into();
    let text = crate::present::render_watch(&hostile, false, 80);
    assert!(!text.contains('\u{1b}'));
    assert!(!text.contains('\u{202e}'));
    assert!(!text.lines().any(|line| line.starts_with("forged")));
}

#[test]
fn watch_summary_flags_failures_and_unknown_actions_but_not_policy_deferral() {
    for (action, ok) in [
        ("fetched", true),
        ("unchanged", true),
        ("proposed", true),
        ("paused", true),
        ("source_missing", false),
        ("access_failed", false),
        ("partial", false),
        ("fetch_failed", false),
        ("future_action", false),
    ] {
        let value = report(
            WEEK.into(),
            0,
            vec![entry(
                "example/model".into(),
                "main".into(),
                None,
                None,
                action,
                "detail".into(),
            )],
        );
        assert_eq!(value.ok, ok, "{action}");
        assert_eq!(value.status, if ok { "watched" } else { "watch_failed" });
    }
    assert!(report(WEEK.into(), 0, Vec::new()).ok);
}

#[test]
fn two_watches_share_one_stage_root_and_clean_up_sealed_plan_stages() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model"), watch("example/two")];
    let http = crate::http::Http::fixture("http://127.0.0.1:1");
    let proposed = run_with(
        &config,
        &stage,
        |repo, _| {
            let mut res = resolution(REVISION);
            res.inventory.source.repo_id = repo.into();
            Ok(res)
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan1 = proposed.entries[0].plan_id.clone().unwrap();
    let plan2 = proposed.entries[1].plan_id.clone().unwrap();
    grant(&config, &plan1);
    grant(&config, &plan2);

    // First watch fetches all 5 files; second watch seeds identical verified files from custody.
    let server = Server::new(responses());
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let fetched = run_with(
        &config,
        &stage,
        |repo, _| {
            let mut res = resolution(REVISION);
            res.inventory.source.repo_id = repo.into();
            Ok(res)
        },
        &io(&live, &origin, NOW, None),
    )
    .unwrap();
    assert_eq!(server.finish().len(), 5);
    assert!(fetched.ok);
    assert_eq!(fetched.entries[0].action, "fetched");
    assert_eq!(fetched.entries[1].action, "fetched");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 2);
    assert!(!stage.join(&plan1).exists());
    assert!(!stage.join(&plan2).exists());
}

#[test]
fn cross_monday_retry_reserves_only_remaining_uncommitted_payload() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = crate::http::Http::fixture("http://127.0.0.1:1");
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan_id = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan_id);

    // Sunday 2026-11-08 23:00:00 UTC is still in week 2026-11-02.
    let sunday_night = NOW + 11 * 3_600;
    assert_eq!(week_start(sunday_night as i64), "2026-11-02");
    // Serve first 3 files cleanly, then truncate the 4th file response.
    let all_bodies = bodies();
    let mut partial = responses();
    let truncated_fourth = {
        let len = all_bodies[3].1.len();
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{len}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
            len - 1
        )
        .into_bytes()
    };
    partial[3] = truncated_fourth;
    partial[3].push(all_bodies[3].1[0]);
    partial.truncate(4);
    let server1 = Server::new(partial);
    let origin1 = server1.origin.clone();
    let live1 = crate::http::Http::fixture(&origin1);
    let attempt1 = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&live1, &origin1, sunday_night, None),
    )
    .unwrap();
    let _ = server1.finish();
    assert_eq!(attempt1.entries[0].action, "fetch_failed");
    assert!(
        stage.join(&plan_id).exists(),
        "unsealed stage must remain for resumption"
    );

    let full_payload: u64 = all_bodies.iter().map(|(_, b, _)| b.len() as u64).sum();
    let remaining_expected: u64 = all_bodies[3..].iter().map(|(_, b, _)| b.len() as u64).sum();
    assert_eq!(period_total(&config, "2026-11-02").unwrap(), full_payload);

    let first = crate::vault::status(&config).unwrap().payload_reads;
    assert_eq!(first.body_bytes, full_payload - remaining_expected + 1);
    assert_eq!(first.unfinished_attempts, 0);

    // Retry Monday 2026-11-09 01:00:00 UTC (week 2026-11-09).
    let monday_morning = sunday_night + 2 * 3_600;
    assert_eq!(week_start(monday_morning as i64), "2026-11-09");
    let server2 = Server::new(responses()[3..].to_vec());
    let origin2 = server2.origin.clone();
    let live2 = crate::http::Http::fixture(&origin2);
    let attempt2 = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&live2, &origin2, monday_morning, None),
    )
    .unwrap();
    assert_eq!(server2.finish().len(), 2);
    assert_eq!(
        attempt2.entries[0].action, "fetched",
        "{}",
        attempt2.entries[0].detail
    );
    assert_eq!(
        period_total(&config, "2026-11-09").unwrap(),
        remaining_expected
    );
    assert!(!stage.join(&plan_id).exists());
    let total = crate::vault::status(&config).unwrap().payload_reads;
    assert_eq!(total.body_bytes, full_payload + 1);
    assert_eq!(total.unfinished_attempts, 0);
    let catalog = open_catalog(&config, false).unwrap();
    let monday: i64 = catalog
        .db
        .query_row(
            "SELECT body_bytes FROM payload_reads WHERE period_start='2026-11-09' AND plan_id=?1",
            [&plan_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(monday, remaining_expected as i64);
}

#[test]
fn missing_observations_survive_reopen_and_retry_without_inventing_bytes() {
    use crate::vault::measurement::{begin, finish};
    let (_dir, config, _) = setup();
    let plan = "ab".repeat(32);
    begin(&config, WEEK, &plan).unwrap();
    // Simulate process loss after the start record, before accounting.
    begin(&config, WEEK, &plan).unwrap();
    finish(&config, WEEK, &plan, 32).unwrap();
    assert!(finish(&config, "2026-11-09", &plan, 32).is_err());
    let total = crate::vault::status(&config).unwrap().payload_reads;
    assert_eq!(total.body_bytes, 32);
    assert_eq!(total.unfinished_attempts, 1);
    assert_eq!(period_total(&config, WEEK).unwrap(), 0);
}

#[test]
fn storage_ceiling_counts_existing_sealed_custody_and_pre_epoch_clock_fails_closed() {
    // Pre-1970 clock fails closed instead of falling back to 0.
    let pre_epoch = std::time::UNIX_EPOCH - std::time::Duration::from_secs(1);
    assert_eq!(unix_now_from(pre_epoch).unwrap_err().code, "invalid_clock");

    // Vault total storage.max_stored_bytes blocks a second revision when
    // sealed custody + second revision exceeds the ceiling.
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let one_payload: u64 = bodies().iter().map(|(_, b, _)| b.len() as u64).sum();
    config.storage.max_stored_bytes = one_payload + one_payload / 2;

    let http = crate::http::Http::fixture("http://127.0.0.1:1");
    let p1 = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap()
    .entries[0]
        .plan_id
        .clone()
        .unwrap();
    grant(&config, &p1);
    let s1 = Server::new(responses());
    let o1 = s1.origin.clone();
    let l1 = crate::http::Http::fixture(&o1);
    let r1 = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&l1, &o1, NOW, None),
    )
    .unwrap();
    assert_eq!(s1.finish().len(), 5);
    assert_eq!(r1.entries[0].action, "fetched");

    let p2 = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(NEXT)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap()
    .entries[0]
        .plan_id
        .clone()
        .unwrap();
    grant(&config, &p2);
    let r2 = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(NEXT)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(r2.entries[0].action, "fetch_failed");
    assert!(
        r2.entries[0].detail.contains("storage.max_stored_bytes"),
        "{}",
        r2.entries[0].detail
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
}

#[test]
fn bounded_segments_and_in_run_retries_complete_within_one_watch_pass() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);

    // Stage with 256-byte segments, injecting one truncated segment on the first file.
    let seg_size = 256usize;
    let mut script = Vec::new();
    let mut injected = false;
    for (_, body, _) in bodies() {
        let mut offset = 0usize;
        while offset < body.len() {
            let end = (offset + seg_size).min(body.len());
            let chunk = &body[offset..end];
            let headers = format!(
                "Content-Range: bytes {}-{}/{}\r\n",
                offset,
                end - 1,
                body.len()
            );
            if !injected && chunk.len() > 10 {
                injected = true;
                let mut truncated = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    offset,
                    end - 1,
                    body.len(),
                    chunk.len()
                )
                .into_bytes();
                truncated.extend_from_slice(&chunk[..5]);
                script.push(truncated);
            }
            script.push(response(206, &headers, chunk));
            offset = end;
        }
    }
    assert!(injected);
    let server = Server::new(script);
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let mut watch_io = io(&live, &origin, NOW, None);
    watch_io.segment_bytes = seg_size as u64;
    watch_io.max_segment_retries = 2;
    let done = run_with(&config, &stage, |_, _| Ok(resolution(REVISION)), &watch_io).unwrap();
    server.finish();
    assert!(done.ok);
    assert_eq!(done.entries[0].action, "fetched");
    assert!(!stage.join(&plan).exists());
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 1);
}

#[test]
fn unrelated_config_edits_preserve_grants_and_sealed_status_while_policy_drop_is_reported() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let proposed = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = proposed.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);

    // Adding a second watch and changing reserved max_parallel_files keeps the grant valid.
    let mut expanded = config.clone();
    expanded.watches.push(watch("example/other"));
    expanded.transfer.max_parallel_files = 4;
    let kept = super::super::grant::current_grant_with(&expanded, &plan, kernel()).unwrap();
    assert_eq!(kept.plan_id, plan);

    // Sealing with the original config, then running watch with the extra watch and
    // max_parallel_files change still sees the sealed revision as unchanged.
    let server = Server::new(responses());
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let fetched = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&live, &origin, NOW, None),
    )
    .unwrap();
    server.finish();
    assert_eq!(fetched.entries[0].action, "fetched");

    let again = run_with(
        &expanded,
        &stage,
        |repo, _| {
            if repo == "example/model" {
                Ok(resolution(REVISION))
            } else {
                Ok(resolution_for(repo, NEXT))
            }
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(again.entries[0].action, "unchanged");
    assert_eq!(again.entries[0].plan_id.as_deref(), Some(plan.as_str()));
    assert_eq!(again.entries[1].action, "proposed");

    // When a grant IS dropped (for example kernel buffer change), watch reports the drop reason.
    let second_plan = again.entries[1].plan_id.clone().unwrap();
    grant(&expanded, &second_plan);
    let mut dropped_io = io(&http, "http://127.0.0.1:1", NOW, None);
    dropped_io.kernel.receive_bytes += 1;
    let dropped_report = run_with(
        &expanded,
        &stage,
        |repo, _| {
            if repo == "example/model" {
                Ok(resolution(REVISION))
            } else {
                Ok(resolution_for(repo, NEXT))
            }
        },
        &dropped_io,
    )
    .unwrap();
    assert_eq!(dropped_report.entries[1].action, "proposed");
    assert!(
        dropped_report.entries[1]
            .detail
            .contains("grant was dropped"),
        "{}",
        dropped_report.entries[1].detail
    );
    let rendered = crate::present::render_watch(&dropped_report, false, 120);
    assert!(rendered.contains("grant was dropped"), "{rendered}");

    // Raising the quota and weekly cap changes the policy digest and so the plan id,
    // but the same commit and file set is still the preserved copy.
    let mut raised = config.clone();
    raised.storage.max_stored_bytes *= 2;
    raised.transfer.max_transfer_bytes_per_period *= 2;
    let after = run_with(
        &raised,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(after.ok);
    assert_eq!(after.entries[0].action, "unchanged");
    let new_plan = after.entries[0].plan_id.clone().unwrap();
    assert_ne!(new_plan, plan);
    assert!(
        after.entries[0].detail.contains("already preserved"),
        "{}",
        after.entries[0].detail
    );
    crate::vault::decide(&raised, &new_plan, crate::vault::Decision::Approved).unwrap();
    let refused = crate::vault::fetch(&raised, &new_plan, &stage).unwrap_err();
    assert_eq!(refused.code, "already_preserved");
    assert_eq!(count(&raised, "SELECT COUNT(*) FROM custody"), 1);

    // A local-baseline record with the same labels is not an upstream copy, and a
    // copy on a volume the config no longer names does not count either.
    let catalog = super::open_catalog(&raised, false).unwrap();
    catalog
        .db
        .execute(
            "UPDATE custody SET provenance='local-baseline' WHERE plan_id=?1",
            [&plan],
        )
        .unwrap();
    drop(catalog);
    let baseline = run_with(
        &raised,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_ne!(
        baseline.entries[0].action, "unchanged",
        "{:?}",
        baseline.entries[0]
    );
    let catalog = super::open_catalog(&raised, false).unwrap();
    catalog
        .db
        .execute(
            "UPDATE custody SET provenance='upstream-verified (ranged https)', volume_label='gone' WHERE plan_id=?1",
            [&plan],
        )
        .unwrap();
    drop(catalog);
    let elsewhere = run_with(
        &raised,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_ne!(
        elsewhere.entries[0].action, "unchanged",
        "{:?}",
        elsewhere.entries[0]
    );
}

fn keep_copy(config: &crate::Config, repo: &str, plan: &str) {
    super::open_catalog(config, false)
        .unwrap()
        .db
        .execute(
            "INSERT INTO custody VALUES (?1, ?2, ?3, 'kept', 'primary', 'model', '[]')",
            rusqlite::params![plan, repo, REVISION],
        )
        .unwrap();
}

#[test]
fn a_publisher_loss_is_recorded_protects_copies_and_clears_only_when_served_again() {
    let (_dir, mut config, stage) = setup();
    keep_copy(&config, "example/model", &"aa".repeat(32));
    keep_copy(&config, "example/model", &"bb".repeat(32));
    config.watches = [
        "example/model",
        "example/gone",
        "example/gated",
        "example/flaky",
    ]
    .into_iter()
    .map(watch)
    .collect();
    let http = closed();
    let failing = |repo: &str, _: &str| -> Result<Resolution> {
        let code = match repo {
            "example/model" => "repository_not_found_or_private",
            "example/gone" => "revision_not_found",
            "example/gated" => "access_restricted",
            _ => "source_status",
        };
        Err(Error::new(code, format!("{repo} failed")))
    };

    let first = run_with(
        &config,
        &stage,
        failing,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(!first.ok);
    let recorded: Vec<_> = first
        .entries
        .iter()
        .map(|entry| (entry.upstream_event, entry.protected_copies))
        .collect();
    assert_eq!(
        recorded,
        vec![
            (Some("repository_unavailable"), Some(2)),
            (Some("revision_missing"), Some(0)),
            (Some("access_restricted"), Some(0)),
            (None, None),
        ]
    );
    let text = crate::present::render_watch(&first, false, 80);
    assert!(
        text.contains("not found or private recorded  2 local copies protected"),
        "{text}"
    );
    assert!(
        !text.contains("example/flaky @ main  no plan\n  upstream"),
        "{text}"
    );
    assert_eq!(count(&config, "SELECT COUNT(*) FROM upstream_events"), 3);
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 2);

    // A second observation keeps the first date and counts again.
    run_with(
        &config,
        &stage,
        failing,
        &io(&http, "http://127.0.0.1:1", NOW + 86_400, None),
    )
    .unwrap();
    let status = crate::vault::status(&config).unwrap();
    assert_eq!(status.preserved.len(), 2);
    let lost = &status.upstream[2];
    assert_eq!(lost.repo_id, "example/model");
    assert_eq!(lost.kind, "repository_unavailable");
    assert_eq!(lost.first_seen, "2026-11-08T12:00:00Z");
    assert_eq!(lost.last_seen, "2026-11-09T12:00:00Z");
    assert_eq!(lost.observations, 2);
    assert!(lost.open);
    assert_eq!((lost.local_copies, lost.replicas), (2, 0));
    assert!(status.upstream.iter().all(|event| event.open));
    let shown = crate::present::render_status(&status, false, 80);
    assert!(
        shown.contains("example/model @ main  not found or private since 2026-11-08"),
        "{shown}"
    );
    assert!(
        shown.contains("2 local copies, 0 replicas; 2 without a second copy"),
        "{shown}"
    );
    assert!(shown.contains("last 2026-11-09, 2 observations"), "{shown}");
    assert!(shown.contains("no local copy was kept"), "{shown}");
    assert!(shown.contains("modelprepper replica --config"), "{shown}");
    assert!(shown.contains("modelprepper replica-budget"), "{shown}");
    assert!(shown.contains("If space allows"), "{shown}");
    assert!(
        shown.lines().all(|line| line.chars().count() <= 80),
        "{shown}"
    );
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["upstream"][2]["kind"], "repository_unavailable");
    assert_eq!(json["upstream"][2]["cleared_at"], serde_json::Value::Null);

    // Served again: the record closes but stays, so the copies stay protected.
    config.watches = vec![watch("example/model")];
    run_with(
        &config,
        &stage,
        |repo, _| Ok(resolution_for(repo, REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW + 2 * 86_400, None),
    )
    .unwrap();
    let status = crate::vault::status(&config).unwrap();
    let back = status
        .upstream
        .iter()
        .find(|event| event.repo_id == "example/model")
        .unwrap();
    assert!(!back.open);
    assert_eq!(back.cleared_at.as_deref(), Some("2026-11-10T12:00:00Z"));
    assert_eq!(back.observations, 2);
    assert_eq!(status.upstream.last().unwrap().repo_id, "example/model");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 2);
    let shown = crate::present::render_status(&status, false, 80);
    assert!(
        shown.contains("example/model @ main  served again 2026-11-10"),
        "{shown}"
    );

    // Lost again: the same record reopens with its original first date.
    run_with(
        &config,
        &stage,
        failing,
        &io(&http, "http://127.0.0.1:1", NOW + 3 * 86_400, None),
    )
    .unwrap();
    let status = crate::vault::status(&config).unwrap();
    let again = status
        .upstream
        .iter()
        .find(|event| event.repo_id == "example/model")
        .unwrap();
    assert!(again.open);
    assert_eq!(again.cleared_at, None);
    assert_eq!(again.first_seen, "2026-11-08T12:00:00Z");
    assert_eq!(again.observations, 3);
}

#[test]
fn a_long_or_hostile_detail_is_bounded_and_not_rendered_raw() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let detail = format!("{}\u{1b}[2J\nforged", "x".repeat(400));
    run_with(
        &config,
        &stage,
        |_, _| Err(Error::new("revision_not_found", detail.clone())),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let status = crate::vault::status(&config).unwrap();
    assert_eq!(status.upstream[0].detail.chars().count(), 300);
    let shown = crate::present::render_status(&status, false, 80);
    assert!(!shown.contains('\u{1b}'), "{shown}");
}

#[test]
fn a_url_spelled_watch_records_under_the_stored_repository_name() {
    let (_dir, mut config, stage) = setup();
    keep_copy(&config, "example/model", &"aa".repeat(32));
    let mut spelled = watch("https://huggingface.co/example/model/");
    spelled.revision = "release-v1".into();
    config.watches = vec![spelled];
    let http = closed();
    let report = run_with(
        &config,
        &stage,
        |_, _| Err(Error::new("repository_not_found_or_private", "gone")),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(report.entries[0].protected_copies, Some(1));
    let status = crate::vault::status(&config).unwrap();
    assert_eq!(status.upstream[0].repo_id, "example/model");
    assert_eq!(status.upstream[0].unreplicated_copies, 1);
    let shown = crate::present::render_status(&status, false, 80);
    assert!(
        shown.contains("example/model @ release-v1  not found"),
        "{shown}"
    );
    assert!(shown.contains("modelprepper replica --config"), "{shown}");
    assert!(shown.contains("modelprepper replica-budget"), "{shown}");
    assert!(shown.contains("If space allows"), "{shown}");
}

#[test]
fn a_busy_catalog_keeps_the_entry_and_the_rest_of_the_pass() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model"), watch("example/other")];
    let http = closed();
    let lock = super::open_catalog(&config, false).unwrap();
    let report = run_with(
        &config,
        &stage,
        |_, _| Err(Error::new("revision_not_found", "gone")),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    );
    drop(lock);
    // The pass still fails on the period total, which needs the catalog. The entries
    // must not have aborted it earlier.
    match report {
        Ok(report) => {
            assert_eq!(report.entries.len(), 2);
            assert!(report.entries.iter().all(|entry| {
                entry.upstream_event == Some("revision_missing")
                    && entry.protected_copies.is_none()
                    && entry.detail.contains("not recorded (writer_busy)")
            }));
        }
        Err(error) => assert_eq!(error.code, "writer_busy"),
    }
    assert_eq!(count(&config, "SELECT COUNT(*) FROM upstream_events"), 0);
}

#[test]
fn a_clock_moving_backwards_keeps_times_ordered() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let lost =
        |_: &str, _: &str| -> Result<Resolution> { Err(Error::new("access_restricted", "gated")) };
    run_with(
        &config,
        &stage,
        lost,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    run_with(
        &config,
        &stage,
        lost,
        &io(&http, "http://127.0.0.1:1", NOW - 86_400, None),
    )
    .unwrap();
    run_with(
        &config,
        &stage,
        |repo, _| Ok(resolution_for(repo, REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW - 2 * 86_400, None),
    )
    .unwrap();
    let event = &crate::vault::status(&config).unwrap().upstream[0];
    assert_eq!(event.first_seen, "2026-11-08T12:00:00Z");
    assert_eq!(event.last_seen, "2026-11-08T12:00:00Z");
    assert_eq!(event.cleared_at.as_deref(), Some("2026-11-08T12:00:00Z"));
    assert_eq!(event.observations, 2);
}

#[test]
fn an_incomplete_listing_does_not_close_an_event() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    run_with(
        &config,
        &stage,
        |_, _| Err(Error::new("revision_not_found", "gone")),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    run_with(
        &config,
        &stage,
        |repo, _| {
            let mut partial = resolution_for(repo, REVISION);
            partial.inventory.complete = false;
            Ok(partial)
        },
        &io(&http, "http://127.0.0.1:1", NOW + 60, None),
    )
    .unwrap();
    assert!(crate::vault::status(&config).unwrap().upstream[0].open);
}

#[test]
fn a_rejected_revision_is_reported_and_a_stray_grant_row_without_approval_is_ignored() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let first = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(first.entries[0].action, "proposed");
    let plan = first.entries[0].plan_id.clone().unwrap();

    // A grant row left by older library use is not authority to transfer.
    super::open_catalog(&config, false)
        .unwrap()
        .db
        .execute(
            "INSERT INTO grants (plan_id, document) VALUES (?1, '{}')",
            [&plan],
        )
        .unwrap();
    let stray = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(stray.entries[0].action, "proposed");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM grants"), 0);

    crate::vault::decide(&config, &plan, crate::vault::Decision::Rejected).unwrap();
    let rejected = run_with(
        &config,
        &stage,
        |_, _| Ok(resolution(REVISION)),
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(rejected.ok);
    assert_eq!(rejected.entries[0].action, "rejected");
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 0);
    let text = crate::present::render_watch(&rejected, false, 80);
    assert!(text.contains("rejected"), "{text}");
    assert!(text.contains("next: modelprepper status"), "{text}");

    let shown = crate::vault::show_proposal(&config, &plan).unwrap();
    let card = crate::present::render_proposal(&shown, false, 80);
    assert!(card.contains("transfer not authorized"), "{card}");
}

const Q4: &[u8] = b"GGUF fixture: a practical Q4_K_M quantization";
const Q8: &[u8] = b"GGUF fixture: a larger Q8_0 quantization";
const Q5: &[u8] = b"GGUF fixture: a Q5_K_M quantization";

fn gguf_resolution(revision: &str) -> Resolution {
    let mut resolved = resolution_for("example/model-GGUF", revision);
    let hashed = |path: &str, bytes: &[u8], role| SourceFile {
        path: path.into(),
        size_bytes: bytes.len() as u64,
        upstream_hash: Some(UpstreamHash {
            algorithm: HashAlgorithm::Sha256,
            value: digest(bytes),
        }),
        role,
        required: false,
    };
    resolved.inventory.layout = "gguf-v1".into();
    resolved.inventory.files = vec![
        hashed("LICENSE", LICENSE, Role::License),
        hashed("model-Q4_K_M.gguf", Q4, Role::Weight),
        hashed("model-Q5_K_M.gguf", Q5, Role::Weight),
        hashed("model-Q8_0.gguf", Q8, Role::Weight),
    ];
    resolved
}

fn gguf_watch(select: &[&str]) -> crate::config::Watch {
    crate::config::Watch {
        profile: Some("selected-gguf-v1".into()),
        select: select.iter().map(|path| (*path).to_owned()).collect(),
        ..watch("example/model-GGUF")
    }
}

fn portfolio_resolve(repo: &str, _: &str) -> crate::Result<Resolution> {
    Ok(if repo == "example/model" {
        resolution(REVISION)
    } else {
        gguf_resolution(NEXT)
    })
}

fn selection_dir(
    config: &crate::Config,
    repo: &str,
    revision: &str,
    layout: &str,
    paths: &[&str],
) -> PathBuf {
    let selection = super::super::adoption::selection_id(layout, paths);
    super::super::adoption::selection_publish_dir(
        &config.volumes[0].path,
        repo,
        revision,
        &selection,
    )
}

#[test]
fn one_vault_keeps_an_original_and_selected_gguf_copies_under_one_quota() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![
        watch("example/model"),
        gguf_watch(&["model-Q4_K_M.gguf"]),
        gguf_watch(&["model-Q8_0.gguf"]),
    ];
    // The whole config, with per-watch profiles, survives a TOML round trip.
    let text = toml::to_string(&config).unwrap();
    assert_eq!(crate::Config::parse(&text).unwrap().watches, config.watches);
    let http = closed();
    let mut calls = Vec::new();
    let proposed = run_with(
        &config,
        &stage,
        |repo, revision| {
            calls.push(repo.to_owned());
            portfolio_resolve(repo, revision)
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    // Two watches of one repository and revision resolve once per pass.
    assert_eq!(calls, ["example/model", "example/model-GGUF"]);
    // Each entry names what its watch keeps; the default watch adds no fields.
    assert_eq!(proposed.entries[0].files_profile, None);
    assert!(proposed.entries[0].selection.is_empty());
    let json = serde_json::to_value(&proposed).unwrap();
    assert!(json["entries"][0].get("files_profile").is_none());
    assert!(json["entries"][0].get("selection").is_none());
    assert_eq!(json["entries"][1]["files_profile"], "selected-gguf-v1");
    assert_eq!(json["entries"][2]["selection"][0], "model-Q8_0.gguf");
    let text = crate::present::render_watch(&proposed, false, 120);
    assert!(text.contains("GGUF model-Q4_K_M.gguf"), "{text}");
    assert!(text.contains("GGUF model-Q8_0.gguf"), "{text}");
    let plans: Vec<String> = proposed
        .entries
        .iter()
        .map(|entry| {
            assert_eq!(entry.action, "proposed", "{entry:?}");
            entry.plan_id.clone().unwrap()
        })
        .collect();
    let original = crate::vault::show_proposal(&config, &plans[0]).unwrap();
    assert_eq!(original.review.files_profile, None);
    assert!(original.review.selection.is_empty());
    assert_eq!(
        original.review.policy_digest,
        digest(&config.canonical_bytes().unwrap())
    );
    let q4 = crate::vault::show_proposal(&config, &plans[1]).unwrap();
    assert!(
        q4.policy_current,
        "a GGUF review is current beside the safetensors default"
    );
    assert_eq!(q4.review.files_profile.as_deref(), Some("selected-gguf-v1"));
    assert_eq!(q4.review.selection, ["model-Q4_K_M.gguf"]);
    assert_ne!(q4.review.policy_digest, original.review.policy_digest);
    let selected: Vec<&str> = q4
        .review
        .selected_files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(selected, ["LICENSE", "model-Q4_K_M.gguf"]);
    assert_eq!(
        q4.review.blockers,
        [crate::plan::Blocker::TransferBackendUnqualified]
    );
    for plan in &plans {
        grant(&config, plan);
    }

    // One pass fetches the original's five files, then each quant fetches only
    // its GGUF weight while seeding the identical LICENSE from verified custody.
    let mut bodies: Vec<Vec<u8>> = responses();
    bodies.extend([ranged(Q4), ranged(Q8)]);
    let server = Server::new(bodies);
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let fetched = run_with(
        &config,
        &stage,
        portfolio_resolve,
        &io(&live, &origin, NOW, None),
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), 7);
    assert!(requests[5].contains("model-Q4_K_M.gguf"));
    assert!(requests[6].contains("model-Q8_0.gguf"));
    for entry in &fetched.entries {
        assert_eq!(entry.action, "fetched", "{entry:?}");
    }
    assert_eq!(count(&config, "SELECT COUNT(*) FROM custody"), 3);
    // One weekly ledger charges every copy against the same cap.
    assert_eq!(count(&config, "SELECT COUNT(*) FROM period_charges"), 3);
    assert!(
        published(&config, REVISION)
            .join("modelprepper-bundle.json")
            .is_file()
    );
    // Two quants of the same commit coexist in their own selection folders.
    let q4_dir = selection_dir(
        &config,
        "example/model-GGUF",
        NEXT,
        "gguf-v1",
        &["LICENSE", "model-Q4_K_M.gguf"],
    );
    let q8_dir = selection_dir(
        &config,
        "example/model-GGUF",
        NEXT,
        "gguf-v1",
        &["LICENSE", "model-Q8_0.gguf"],
    );
    assert_ne!(q4_dir, q8_dir);
    assert_eq!(fs::read(q4_dir.join("model-Q4_K_M.gguf")).unwrap(), Q4);
    assert_eq!(fs::read(q8_dir.join("model-Q8_0.gguf")).unwrap(), Q8);
    assert!(!q4_dir.join("model-Q8_0.gguf").exists());
    for plan in &plans {
        assert!(crate::vault::verify_sealed(&config, plan).unwrap().matched);
    }

    let again = run_with(
        &config,
        &stage,
        portfolio_resolve,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    for (entry, plan) in again.entries.iter().zip(&plans) {
        assert_eq!(entry.action, "unchanged", "{entry:?}");
        assert_eq!(entry.plan_id.as_deref(), Some(plan.as_str()));
    }
}

#[test]
fn a_changed_selection_is_a_new_review_and_unrelated_watches_change_nothing() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model"), gguf_watch(&["model-Q8_0.gguf"])];
    let http = closed();
    let first = run_with(
        &config,
        &stage,
        portfolio_resolve,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let original = first.entries[0].plan_id.clone().unwrap();
    let q8 = first.entries[1].plan_id.clone().unwrap();
    grant(&config, &original);
    grant(&config, &q8);

    // Adding an unrelated watch, original or GGUF, keeps every review and grant current.
    let mut added = config.clone();
    added.watches.push(watch("example/other"));
    added.watches.push(gguf_watch(&["model-Q4_K_M.gguf"]));
    added.validate().unwrap();
    for plan in [&original, &q8] {
        assert!(
            crate::vault::show_proposal(&added, plan)
                .unwrap()
                .policy_current
        );
        super::super::grant::current_grant_with(&added, plan, kernel()).unwrap();
    }

    // Changing the watch's selection gives a new review under a new digest. The
    // old grant does not authorize the new file set, so nothing is fetched.
    let mut changed = config.clone();
    changed.watches[1] = gguf_watch(&["model-Q5_K_M.gguf"]);
    let next = run_with(
        &changed,
        &stage,
        portfolio_resolve,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(next.entries[1].action, "proposed", "{:?}", next.entries[1]);
    let q5 = next.entries[1].plan_id.clone().unwrap();
    assert_ne!(q5, q8);
    let q5_review = crate::vault::show_proposal(&changed, &q5).unwrap();
    let q8_review = crate::vault::show_proposal(&changed, &q8).unwrap();
    assert_ne!(
        q5_review.review.policy_digest,
        q8_review.review.policy_digest
    );
    assert_eq!(
        q8_review.review.policy_digest,
        changed
            .policy_digest_for(Some("selected-gguf-v1"), &["model-Q8_0.gguf".into()])
            .unwrap()
    );
    assert_ne!(
        q8_review.review.policy_digest,
        changed
            .policy_digest_for(Some("selected-gguf-v1"), &["model-Q5_K_M.gguf".into()])
            .unwrap()
    );
    assert_eq!(
        super::super::grant::current_grant_with(&changed, &q5, kernel())
            .unwrap_err()
            .code,
        "grant_not_recorded"
    );

    // Switching the watch back to the vault default profile also proposes anew.
    let mut defaulted = config.clone();
    defaulted.watches[1] = watch("example/model-GGUF");
    let plain = run_with(
        &defaulted,
        &stage,
        portfolio_resolve,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plain_plan = plain.entries[1].plan_id.clone().unwrap();
    assert_ne!(plain_plan, q8);
    let plain_review = crate::vault::show_proposal(&defaulted, &plain_plan).unwrap();
    assert_eq!(plain_review.review.files_profile, None);
    assert!(
        plain_review
            .review
            .blockers
            .contains(&crate::plan::Blocker::UnsupportedLayout)
    );

    // A plan-relevant policy edit makes every review stale, GGUF ones included,
    // and drops their grants.
    let mut tighter = config.clone();
    tighter.storage.min_free_bytes += 1;
    for plan in [&original, &q8] {
        assert!(
            !crate::vault::show_proposal(&tighter, plan)
                .unwrap()
                .policy_current
        );
    }
    let dropped = super::super::grant::current_grant_with(&tighter, &q8, kernel()).unwrap_err();
    assert_eq!(dropped.code, "grant_dropped");

    // Making selected GGUF the vault default leaves a review that already named
    // that profile current, and turns the safetensors review stale.
    let mut gguf_default = config.clone();
    gguf_default.files.profile = "selected-gguf-v1".into();
    gguf_default.watches = vec![gguf_watch(&["model-Q8_0.gguf"])];
    assert!(
        !crate::vault::show_proposal(&gguf_default, &original)
            .unwrap()
            .policy_current
    );
    assert!(
        crate::vault::show_proposal(&gguf_default, &q8)
            .unwrap()
            .policy_current
    );
}

#[test]
fn an_approved_gguf_watch_keeps_its_plan_when_the_vault_default_changes() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![gguf_watch(&["model-Q8_0.gguf"])];
    let http = closed();
    let first = run_with(
        &config,
        &stage,
        portfolio_resolve,
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    let plan = first.entries[0].plan_id.clone().unwrap();
    grant(&config, &plan);

    // The owner makes selected GGUF the vault default and drops the now
    // redundant profile line. The same files are the same review and grant.
    let mut gguf_default = config.clone();
    gguf_default.files.profile = "selected-gguf-v1".into();
    gguf_default.watches[0].profile = None;
    gguf_default.validate().unwrap();
    assert!(
        crate::vault::show_proposal(&gguf_default, &plan)
            .unwrap()
            .policy_current
    );
    super::super::grant::current_grant_with(&gguf_default, &plan, kernel()).unwrap();
    let server = Server::new(vec![ranged(LICENSE), ranged(Q8)]);
    let origin = server.origin.clone();
    let live = crate::http::Http::fixture(&origin);
    let fetched = run_with(
        &gguf_default,
        &stage,
        portfolio_resolve,
        &io(&live, &origin, NOW, None),
    )
    .unwrap();
    assert_eq!(server.finish().len(), 2);
    assert_eq!(
        fetched.entries[0].action, "fetched",
        "{:?}",
        fetched.entries[0]
    );
    assert_eq!(fetched.entries[0].plan_id.as_deref(), Some(plan.as_str()));
    assert_eq!(count(&gguf_default, "SELECT COUNT(*) FROM proposals"), 1);
}

#[test]
fn two_watches_of_one_missing_source_record_one_observation_per_pass() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![
        gguf_watch(&["model-Q4_K_M.gguf"]),
        gguf_watch(&["model-Q8_0.gguf"]),
    ];
    let http = closed();
    let mut calls = 0;
    let missing = run_with(
        &config,
        &stage,
        |_, _| {
            calls += 1;
            Err(Error::new(
                "revision_not_found",
                "publisher removed the commit",
            ))
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert_eq!(calls, 1);
    for entry in &missing.entries {
        assert_eq!(entry.action, "source_missing");
        assert_eq!(entry.upstream_event, Some("revision_missing"));
        assert_eq!(entry.protected_copies, Some(0));
    }
    let events = crate::vault::status(&config).unwrap().upstream;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].observations, 1);
    assert!(events[0].open);

    // Served again: both watches resolve once and the event closes once.
    let mut calls = 0;
    let served = run_with(
        &config,
        &stage,
        |repo, revision| {
            calls += 1;
            portfolio_resolve(repo, revision)
        },
        &io(&http, "http://127.0.0.1:1", NOW + 60, None),
    )
    .unwrap();
    assert_eq!(calls, 1);
    assert!(
        served
            .entries
            .iter()
            .all(|entry| entry.action == "proposed")
    );
    let events = crate::vault::status(&config).unwrap().upstream;
    assert_eq!(events[0].observations, 1);
    assert!(!events[0].open);
}

#[test]
fn concurrent_plans_cannot_both_reserve_the_last_payload_allowance() {
    let (_dir, config, _) = setup();
    let start = std::sync::Barrier::new(2);
    let reserve = |plan: &str| {
        start.wait();
        match reserve_remaining_charge(&config, WEEK, plan, 10, 10) {
            Ok(admitted) => admitted,
            Err(error) if error.code == "writer_busy" => false,
            Err(error) => panic!("unexpected reservation error: {error:?}"),
        }
    };
    let a = "ad".repeat(32);
    let b = "bc".repeat(32);
    let (first, second) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| reserve(&a));
        let second = reserve(&b);
        (worker.join().unwrap(), second)
    });
    assert_ne!(first, second);
    assert_eq!(period_total(&config, WEEK).unwrap(), 10);
    let (winner, loser) = if first { (&a, &b) } else { (&b, &a) };
    assert!(reserve_remaining_charge(&config, WEEK, winner, 5, 10).unwrap());
    assert!(!reserve_remaining_charge(&config, WEEK, loser, 1, 10).unwrap());
}

#[test]
fn alerts_require_publisher_evidence_and_clear_after_a_successful_watch() {
    let (_dir, mut config, stage) = setup();
    config.watches = vec![watch("example/model")];
    let http = closed();
    let pass = |code| {
        run_with(
            &config,
            &stage,
            |repo, _| match code {
                Some(c) => Err(Error::new(c, "fixture")),
                None => Ok(resolution_for(repo, REVISION)),
            },
            &io(&http, "http://127.0.0.1:1", NOW, None),
        )
        .unwrap()
    };
    pass(Some("source_status"));
    assert_eq!(crate::vault::alerts(&config).unwrap().open_count, 0);
    pass(Some("access_restricted"));
    pass(Some("access_restricted"));
    use clap::Parser;
    let file = stage.with_file_name("alerts.toml");
    fs::write(&file, toml::to_string(&config).unwrap()).unwrap();
    let check = || {
        let args = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "alerts",
            "--config",
            file.to_str().unwrap(),
            "--fail-on-open",
        ])
        .unwrap();
        let crate::cli::CommandOutput::Json(value) = crate::cli::execute(args).unwrap() else {
            panic!()
        };
        value
    };
    let active = check();
    assert_eq!(active["ok"], false);
    assert_eq!(active["open_count"], 1);
    let brief = crate::vault::brief(&config).unwrap();
    assert_eq!(brief.open_alerts, 1);
    let report = crate::vault::alerts(&config).unwrap();
    assert_eq!(
        brief.latest_open_observation_utc.as_ref(),
        Some(&report.alerts[0].last_seen)
    );
    let text = crate::present::render_brief(&brief, false, 80);
    assert!(text.contains("open alerts") && !text.contains(&report.alerts[0].repo_id));
    assert_eq!(report.open_count, 1);
    assert_eq!(report.alerts[0].observations, 2);
    assert_eq!(
        crate::vault::overview(&config).unwrap().summary.open_alerts,
        1
    );
    let shown = crate::present::render_alerts(&report, false, 80);
    assert!(shown.contains("gated or private"));
    assert!(shown.contains("no local copy"));
    pass(None);
    assert_eq!(check()["open_count"], 0);
    assert_eq!(
        crate::vault::brief(&config)
            .unwrap()
            .latest_open_observation_utc,
        None
    );
    assert_eq!(crate::vault::alerts(&config).unwrap().open_count, 0);
    assert_eq!(crate::vault::status(&config).unwrap().upstream.len(), 1);
}

#[test]
fn watch_detects_hub_id_replacement_rename_and_unsupported_hash_algorithm() {
    let (_dir, config, stage) = setup();
    let http = closed();
    let mut cfg = config;
    cfg.watches = vec![watch("example/model"), watch("example/other")];
    let mut r1 = resolution_for("example/model", REVISION);
    r1.hub_repo_id = Some("0123456789abcdef01234567".into());
    r1.hub_created_at = Some("2025-01-01T00:00:00Z".into());
    let r2 = resolution_for("example/other", NEXT);
    let report = run_with(
        &cfg,
        &stage,
        |repo, _| {
            if repo == "example/model" {
                Ok(Resolution {
                    schema_version: r1.schema_version,
                    mode: r1.mode,
                    transfer_authorized: r1.transfer_authorized,
                    inventory: r1.inventory.clone(),
                    evidence: r1.evidence.clone(),
                    terms_not_captured: r1.terms_not_captured.clone(),
                    hub_repo_id: r1.hub_repo_id.clone(),
                    hub_created_at: r1.hub_created_at.clone(),
                })
            } else {
                Err(Error::new(
                    "unsupported_object_format",
                    "repository uses unsupported git hash algorithm 'sha256'",
                ))
            }
        },
        &io(&http, "http://127.0.0.1:1", NOW, None),
    )
    .unwrap();
    assert!(!report.ok);
    assert_eq!(report.entries[0].action, "proposed");
    assert_eq!(report.entries[1].action, "partial");

    // Simulate a replaced repository under the same name with a different _id.
    let mut replaced = resolution_for("example/model", NEXT);
    replaced.hub_repo_id = Some("fedcba9876543210fedcba98".into());
    replaced.hub_created_at = Some("2026-06-01T00:00:00Z".into());
    let report2 = run_with(
        &cfg,
        &stage,
        |repo, _| {
            if repo == "example/model" {
                Ok(Resolution {
                    schema_version: replaced.schema_version,
                    mode: replaced.mode,
                    transfer_authorized: replaced.transfer_authorized,
                    inventory: replaced.inventory.clone(),
                    evidence: replaced.evidence.clone(),
                    terms_not_captured: replaced.terms_not_captured.clone(),
                    hub_repo_id: replaced.hub_repo_id.clone(),
                    hub_created_at: replaced.hub_created_at.clone(),
                })
            } else {
                Ok(Resolution {
                    schema_version: r2.schema_version,
                    mode: r2.mode,
                    transfer_authorized: r2.transfer_authorized,
                    inventory: r2.inventory.clone(),
                    evidence: r2.evidence.clone(),
                    terms_not_captured: r2.terms_not_captured.clone(),
                    hub_repo_id: Some("aaaaaaaaaaaaaaaaaaaaaaaa".into()),
                    hub_created_at: None,
                })
            }
        },
        &io(&http, "http://127.0.0.1:1", NOW + 10, None),
    )
    .unwrap();
    assert_eq!(
        report2.entries[0].upstream_event,
        Some("repository_replaced")
    );
    assert_eq!(report2.entries[1].action, "proposed");
    let alerts = crate::vault::alerts(&cfg).unwrap();
    assert!(
        alerts
            .alerts
            .iter()
            .any(|e| e.kind == "repository_replaced" && e.open)
    );
    let status = crate::vault::status(&cfg).unwrap();
    assert!(!status.source_identities.is_empty());

    // Simulate a rename: new repo_id carrying the already-seen _id.
    cfg.watches = vec![watch("example/renamed")];
    let report3 = run_with(
        &cfg,
        &stage,
        |_, _| {
            let mut moved = resolution_for("example/renamed", NEXT);
            moved.hub_repo_id = Some("fedcba9876543210fedcba98".into());
            Ok(moved)
        },
        &io(&http, "http://127.0.0.1:1", NOW + 20, None),
    )
    .unwrap();
    assert_eq!(report3.entries[0].action, "proposed");
    assert!(report3.entries[0].detail.contains("renamed"));
}
