//! Publish one approved revision inside its current grant. A directory rename
//! without `modelprepper-bundle.json` is not a seal.
use super::{adoption, check_path, grant, open_catalog, protect, report, review, watch};
use crate::{
    Config, Error, Result,
    inventory::{Source, SourceFile, UpstreamHash},
    transfer::{KernelSocketBuffers, RevisionStage, measure_kernel_socket_buffers},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) const BUNDLE_NAME: &str = "modelprepper-bundle.json";
/// Bounded per-segment range size for ranged fetches (256 MiB).
pub(super) const FETCH_SEGMENT_BYTES: u64 = 256 * 1024 * 1024;
/// Bounded in-run retries per segment for transient body interruptions.
pub(super) const DEFAULT_SEGMENT_RETRIES: usize = 3;
/// Base backoff between transient in-run segment retries.
pub(super) const DEFAULT_RETRY_BACKOFF: Duration = Duration::from_secs(2);

pub(super) const BUNDLE_CAP: u64 = 1024 * 1024;
const RESERVATION_CAP: u64 = 64 * 1024;

pub const PROVENANCE_RANGED_HTTPS: &str = "upstream-verified (ranged https)";

/// Where a seal test stops. Neither point writes a custody row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealStop {
    BeforeRename,
    BeforeCatalog,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Publication {
    Ordinary,
    Keep,
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// One published revision of an approved review. `workspace_bytes` stays null.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Seal {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: &'static str,
    pub path: PathBuf,
    pub file_count: usize,
    pub size_bytes: u64,
    pub license_id: String,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub seeded_files: usize,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub seeded_bytes: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reservation {
    schema_version: u32,
    plan_id: String,
    policy_digest: String,
    volume_id: String,
    payload_bytes: u64,
    file_count: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleDocument {
    schema_version: u32,
    bundle_id: String,
    source: Source,
    profile: String,
    rights: BundleRights,
    files: Vec<BundleFile>,
    excluded: Vec<String>,
    dependencies: Vec<String>,
    /// Absent on a seal written before provenance was stored in the bundle.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    provenance: String,
    /// Code-free tokenizer directory runtimes should use. Present only when the
    /// root tokenizer needs repository code, which is excluded and never run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokenizer_directory: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleRights {
    license_id: String,
    status: String,
    /// Publisher terms files kept beside the license. They are not license-matched
    /// and do not change `status`. Omitted when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    policy_paths: Vec<String>,
}

/// What a bundle manifest lists besides its identity and rights verdict.
pub(super) struct BundleContents<'a> {
    pub(super) files: Vec<BundleFile>,
    pub(super) excluded: &'a [String],
    pub(super) policy_paths: Vec<String>,
    pub(super) tokenizer_directory: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BundleFile {
    pub(super) path: String,
    pub(super) size_bytes: u64,
    pub(super) sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) upstream_hash: Option<UpstreamHash>,
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) struct PublishedBundle {
    pub bundle_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub profile: String,
    pub provenance: String,
    pub files: Vec<PublishedFile>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PublishedFile {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub sha512: Option<String>,
}

struct Prepared {
    vault_id: String,
    plan_id: String,
    repo: String,
    revision: String,
    license_id: String,
    source: Source,
    selected: Vec<SourceFile>,
    excluded: Vec<String>,
    payload_bytes: u64,
    min_free_bytes: u64,
    policy_digest: String,
    volume_id: String,
    volume_label: String,
    volume_path: PathBuf,
    available: u64,
    published: PathBuf,
    legacy_published: PathBuf,
    relative: String,
    copy_root: PathBuf,
    reservation: PathBuf,
    layout: String,
    tokenizer_directory: Option<String>,
}

/// Fetch one granted revision and seal it. The payload socket stays closed until the grant checks.
pub fn fetch(config: &Config, plan_id: &str, stage: &Path) -> Result<Seal> {
    fetch_with_progress(config, plan_id, stage, |_, _| true)
}

/// Fetch with a checkpoint before each request (including retries) and before sealing.
/// The callback receives committed payload bytes and total selected payload bytes.
/// Returning false yields `transfer_paused` and retains staging and budget charges.
/// A pause cannot interrupt an in-flight request or publication. Recovery of an
/// already published seal has neither step and can succeed without a callback.
pub fn fetch_with_progress(
    config: &Config,
    plan_id: &str,
    stage: &Path,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<Seal> {
    let kernel = measure_kernel_socket_buffers()?;
    let http = crate::http::Http::routed(config.proxy())?;
    let io = fetch_io(&http, "https://huggingface.co", kernel, None)?;
    fetch_in_period_with_progress(config, plan_id, stage, &io, progress)
}

/// Publish new keep selections with protection already in the directory at
/// rename time, and commit their catalog pin together with custody.
pub(super) fn fetch_protected_with_progress(
    config: &Config,
    plan_id: &str,
    stage: &Path,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<Seal> {
    let kernel = measure_kernel_socket_buffers()?;
    let http = crate::http::Http::routed(config.proxy())?;
    let io = fetch_io(&http, "https://huggingface.co", kernel, None)?;
    fetch_with_clock(
        config,
        plan_id,
        stage,
        &io,
        progress,
        watch::unix_now,
        Publication::Keep,
    )
}

fn fetch_io<'a>(
    http: &'a crate::http::Http,
    base: &'a str,
    kernel: KernelSocketBuffers,
    stop: Option<SealStop>,
) -> Result<watch::WatchIo<'a>> {
    Ok(watch::WatchIo {
        now: watch::unix_now()?,
        http,
        base,
        kernel,
        stop,
        segment_bytes: FETCH_SEGMENT_BYTES,
        max_segment_retries: DEFAULT_SEGMENT_RETRIES,
        retry_backoff: if cfg!(test) {
            Duration::ZERO
        } else {
            DEFAULT_RETRY_BACKOFF
        },
    })
}

#[cfg(test)]
pub(crate) fn fetch_with(
    config: &Config,
    plan_id: &str,
    stage: &Path,
    http: &crate::http::Http,
    base: &str,
    kernel: KernelSocketBuffers,
    stop: Option<SealStop>,
) -> Result<Seal> {
    fetch_in_period(config, plan_id, stage, &fetch_io(http, base, kernel, stop)?)
}

pub(super) fn fetch_in_period(
    config: &Config,
    plan_id: &str,
    stage: &Path,
    io: &watch::WatchIo<'_>,
) -> Result<Seal> {
    fetch_in_period_with_progress(config, plan_id, stage, io, |_, _| true)
}

fn fetch_in_period_with_progress(
    config: &Config,
    plan_id: &str,
    stage: &Path,
    io: &watch::WatchIo<'_>,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<Seal> {
    fetch_with_clock(
        config,
        plan_id,
        stage,
        io,
        progress,
        watch::unix_now,
        Publication::Ordinary,
    )
}

fn fetch_with_clock(
    config: &Config,
    plan_id: &str,
    stage: &Path,
    io: &watch::WatchIo<'_>,
    mut progress: impl FnMut(u64, u64) -> bool,
    mut clock: impl FnMut() -> Result<u64>,
    publication: Publication,
) -> Result<Seal> {
    let window = &config.schedule.download_window_utc;
    let mut check_window = |offset_secs: u64| {
        if crate::download_window::allows(window, clock()?.saturating_add(offset_secs))? {
            return Ok(());
        }
        Err(Error::new(
            "download_window_closed",
            format!(
                "Downloads paused outside {window} UTC. Retry this plan during the window to reuse staged bytes."
            ),
        ))
    };
    let watch::WatchIo {
        now,
        http,
        base,
        kernel,
        stop,
        segment_bytes,
        max_segment_retries,
        retry_backoff,
    } = *io;
    let catalog = open_catalog(config, false)?;
    let prepared = prepare_locked(&catalog, config, plan_id, kernel)?;
    let stage_root = checked_stage(config, stage)?;
    let plan_stage = stage_root.join(plan_id);
    check_path(&plan_stage)?;
    if let Some(seal) = recover(&prepared, &catalog, publication)? {
        remove_dir_if_present(&plan_stage)?;
        return Ok(seal);
    }
    check_storage_ceiling(&catalog, config, &prepared)?;
    check_bundle_paths(prepared.selected.iter().map(|file| file.path.as_str()))?;
    drop(catalog);
    crate::filesystem::admit(&stage_root, crate::filesystem::Purpose::Staging)?;
    check_path(&plan_stage)?;
    let files = prepared.selected.clone();
    let bound = crate::transfer::revision_disk_bound(files.len())?;
    let overhead = bound
        .side_file_bytes
        .checked_add(bound.manifest_bytes)
        .ok_or_else(|| Error::new("size_overflow", "staging overhead exceeds u64 capacity"))?;
    let remaining_copy = remaining_copy_bytes(&prepared.copy_root, &prepared.selected)?;
    let stage_available = available_space_for(&stage_root)?;
    let same_device = crate::filesystem::same_filesystem(&stage_root, &prepared.volume_path)?;
    let period = watch::week_start(i64::try_from(now).unwrap_or(i64::MAX));
    let created_stage = !plan_stage.exists();
    let mut session = if !created_stage {
        RevisionStage::open(&plan_stage, &prepared.source, &files)?
    } else {
        // Reserve stage directory only when we might seed or download.
        // Window gating runs right after custody seeding when bytes remain.
        let initial_need = prepared.payload_bytes;
        // Check if custody seeding can eliminate part of the download before
        // enforcing the weekly transfer ceiling; stage space still holds the set.
        workspace_admission_fits(
            same_device,
            stage_available,
            prepared.available,
            initial_need,
            remaining_copy,
            overhead,
            prepared.min_free_bytes,
        )?;
        if !stage_root.exists() {
            fs::create_dir_all(&stage_root).map_err(super::io)?;
        }
        RevisionStage::create(&plan_stage, &prepared.source, &files)?
    };
    let (seeded_files, seeded_bytes) = seed_unstaged_from_custody(config, &mut session, &files)?;
    let remaining_bytes = session.remaining_bytes()?;
    if remaining_bytes > 0 {
        if let Err(error) = check_window(0) {
            if created_stage && seeded_files == 0 {
                drop(session);
                let _ = remove_dir_if_present(&plan_stage);
            }
            return Err(error);
        }
        workspace_admission_fits(
            same_device,
            stage_available,
            prepared.available,
            remaining_bytes,
            remaining_copy,
            overhead,
            prepared.min_free_bytes,
        )?;
        if !watch::reserve_remaining_charge(
            config,
            &period,
            plan_id,
            remaining_bytes,
            config.transfer.max_transfer_bytes_per_period,
        )? {
            return Err(Error::new(
                "period_budget_exhausted",
                "the utc-week transfer ceiling leaves no room for this revision",
            ));
        }
    }
    let ceiling = segment_bytes.max(1);
    // Start small so even the first checkpoint can fit a slow connection.
    // Keep the request bound finite even on a persistently slow route.
    let floor = ceiling.min(1024 * 1024);
    let mut allowance = floor;
    let planned_segments = files.iter().fold(0usize, |sum, file| {
        let chunks = usize::try_from(file.size_bytes.div_ceil(floor).max(1)).unwrap_or(usize::MAX);
        sum.saturating_add(chunks)
    });
    let retry_headroom = planned_segments.saturating_mul(max_segment_retries);
    let cap = planned_segments
        .saturating_add(retry_headroom)
        .saturating_add(files.len().saturating_mul(2))
        .max(1);
    let mut steps = 0usize;
    let mut consecutive_retries = 0usize;
    loop {
        let remaining = session.remaining_bytes()?;
        if remaining > 0 && steps >= cap {
            return Err(Error::new(
                "transfer_interrupted",
                "the staged revision did not finish within its request bound",
            ));
        }
        let committed = prepared
            .payload_bytes
            .checked_sub(remaining)
            .ok_or_else(|| {
                Error::new("invalid_proposal", "staging exceeds the reviewed payload")
            })?;
        if !progress(committed, prepared.payload_bytes) {
            return Err(Error::new(
                "transfer_paused",
                "Transfer paused. Resume this plan with the same downloads folder to reuse staged bytes.",
            ));
        }
        if remaining == 0 {
            break;
        }
        check_window(0)?;
        steps += 1;
        super::measurement::begin(config, &period, plan_id)?;
        #[cfg(test)]
        crate::fixture::transfer_checkpoint("before_request");
        let attempt = http.segment_scope();
        let started = std::time::Instant::now();
        let result = session.stage_next_with(&attempt, base, allowance);
        let elapsed = started.elapsed();
        super::measurement::finish(config, &period, plan_id, attempt.payload_read())?;
        match result {
            Ok(_) => {
                consecutive_retries = 0;
                if attempt.payload_read() == allowance && elapsed.as_secs() < 5 {
                    allowance = allowance.saturating_mul(2).min(ceiling);
                }
            }
            Err(error)
                if is_retryable_segment_error(&error)
                    && consecutive_retries < max_segment_retries
                    && steps < cap =>
            {
                consecutive_retries += 1;
                if error.code == "source_read_failed" && attempt.payload_read() > 0 {
                    allowance = smaller_range(allowance, attempt.payload_read(), floor);
                }
                if !retry_backoff.is_zero() {
                    let shift = u32::try_from(consecutive_retries - 1).unwrap_or(4).min(4);
                    let wait = match error.retry_after_seconds {
                        Some(secs) => std::time::Duration::from_secs(
                            secs.min(crate::http::MAX_RETRY_AFTER_SECONDS),
                        ),
                        None => retry_backoff.saturating_mul(1u32 << shift),
                    };
                    if check_window(wait.as_secs()).is_err() {
                        return Err(Error::new(
                            "download_window_closed",
                            format!(
                                "Downloads paused outside {window} UTC while waiting to retry. Retry this plan during the window to reuse staged bytes."
                            ),
                        ));
                    }
                    std::thread::sleep(wait);
                }
            }
            Err(error) => return Err(error),
        }
    }
    let mut seal = copy_and_publish(config, plan_id, kernel, &session, stop, publication)?;
    seal.seeded_files = seeded_files;
    seal.seeded_bytes = seeded_bytes;
    drop(session);
    remove_dir_if_present(&plan_stage)?;
    Ok(seal)
}

/// Seal a frozen set that is already staged. This does not open a socket.
pub fn seal_staged(config: &Config, plan_id: &str, stage: &RevisionStage) -> Result<Seal> {
    seal_staged_with(
        config,
        plan_id,
        stage,
        measure_kernel_socket_buffers()?,
        None,
    )
}

pub(crate) fn seal_staged_with(
    config: &Config,
    plan_id: &str,
    stage: &RevisionStage,
    kernel: KernelSocketBuffers,
    stop: Option<SealStop>,
) -> Result<Seal> {
    copy_and_publish(config, plan_id, kernel, stage, stop, Publication::Ordinary)
}

/// Check stage and destination space before opening a payload socket.
/// When stage and destination share a filesystem, both remaining copies,
/// staging overhead, and the free-space reserve must fit together.
pub(crate) fn workspace_admission_fits(
    same_device: bool,
    stage_available: u64,
    dest_available: u64,
    remaining_stage: u64,
    remaining_copy: u64,
    overhead: u64,
    min_free: u64,
) -> Result<()> {
    let stage_need = remaining_stage.checked_add(overhead).ok_or_else(|| {
        Error::new(
            "size_overflow",
            "staged payload and side-file bounds exceed u64 capacity",
        )
    })?;
    if same_device {
        let total = stage_need
            .checked_add(remaining_copy)
            .and_then(|sum| sum.checked_add(min_free))
            .ok_or_else(|| {
                Error::new(
                    "size_overflow",
                    "shared staging and publication space exceeds u64 capacity",
                )
            })?;
        let available = stage_available.min(dest_available);
        if available < total {
            return Err(Error::new(
                "insufficient_space",
                "the shared filesystem does not have room for staging, publication, and the configured free reserve",
            ));
        }
        return Ok(());
    }
    if stage_available < stage_need {
        return Err(Error::new(
            "insufficient_space",
            "the staging filesystem does not have room for the remaining payload and checkpoint files",
        ));
    }
    reservation_fits(dest_available, remaining_copy, min_free)
}

/// Payload plus the configured free reserve must fit. This is not `workspace_bytes`.
pub(crate) fn reservation_fits(available: u64, payload: u64, reserve: u64) -> Result<()> {
    let need = payload.checked_add(reserve).ok_or_else(|| {
        Error::new(
            "size_overflow",
            "payload and free-space reserve exceed u64 capacity",
        )
    })?;
    if available < need {
        return Err(Error::new(
            "insufficient_space",
            "the destination does not have the payload plus the configured free reserve",
        ));
    }
    Ok(())
}

/// A portable bundle needs its root manifest path (and any `<16-hex>/modelprepper-bundle.json`
/// selection-bundle slot) free on a case-insensitive destination, including child prefixes.
pub(super) fn check_bundle_paths<'a>(mut paths: impl Iterator<Item = &'a str>) -> Result<()> {
    fn is_reserved_name(name: &str) -> bool {
        const SIDECAR_TMP: &str = ".modelprepper-protected.tmp-";
        name.eq_ignore_ascii_case(BUNDLE_NAME)
            || name.eq_ignore_ascii_case(super::protect::SIDECAR_NAME)
            || name.eq_ignore_ascii_case(super::parity::PARITY_SIDECAR)
            || name.eq_ignore_ascii_case(super::parity::PARITY_TMP)
            || name.eq_ignore_ascii_case(super::signing::BUNDLE_SIG_NAME)
            || name.eq_ignore_ascii_case(super::signing::BUNDLE_SIG_TMP)
            || name.eq_ignore_ascii_case(super::view::VIEW_MANIFEST)
            || name
                .get(..SIDECAR_TMP.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(SIDECAR_TMP))
    }
    fn is_hex16(part: &str) -> bool {
        part.len() == 16 && part.bytes().all(|b| b.is_ascii_hexdigit())
    }
    if paths.any(|path| {
        let mut parts = path.split('/');
        match (parts.next(), parts.next()) {
            (Some(first), _) if is_reserved_name(first) => true,
            (Some(first), Some(second)) if is_hex16(first) && is_reserved_name(second) => true,
            _ => false,
        }
    }) {
        return Err(Error::new(
            "destination_conflict",
            "a payload path conflicts with a bundle manifest path",
        ));
    }
    Ok(())
}

#[cfg(test)]
fn prepare(config: &Config, plan_id: &str, kernel: KernelSocketBuffers) -> Result<Prepared> {
    prepare_locked(&open_catalog(config, false)?, config, plan_id, kernel)
}

fn prepare_locked(
    catalog: &super::Catalog,
    config: &Config,
    plan_id: &str,
    kernel: KernelSocketBuffers,
) -> Result<Prepared> {
    grant::current_grant_locked(catalog, config, plan_id, kernel)?;
    let proposal = review::load(catalog, config, plan_id)?;
    if let Some(row) = super::restore::load_custody(catalog, plan_id)?
        && row.provenance != PROVENANCE_RANGED_HTTPS
    {
        return Err(Error::new(
            "already_preserved",
            "This review already has a local copy. Verify the recorded copy instead.",
        ));
    }
    if proposal.decision != review::Decision::Approved {
        return Err(Error::new(
            "proposal_not_approved",
            "fetch requires an approved source review; run decide --decision approve",
        ));
    }
    {
        let source = &proposal.review.inventory.source;
        let paths: Vec<&str> = proposal
            .review
            .selected_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        if let Some(held) = super::adoption::preserved_as(
            catalog,
            &super::adoption::config_volumes(config),
            &source.repo_id,
            &source.resolved_revision,
            &paths,
        )? && held != plan_id
        {
            return Err(Error::new(
                "already_preserved",
                format!(
                    "this commit and file set is already preserved under plan {held}; nothing to fetch"
                ),
            ));
        }
    }
    let status = report(catalog, config)?;
    let volume = status
        .volumes
        .iter()
        .find(|volume| volume.volume_id == proposal.review.volume_id)
        .ok_or_else(|| Error::new("invalid_proposal", "review volume is not in this vault"))?;
    if volume.state != "mounted" {
        return Err(Error::new(
            "volume_unavailable",
            "connect the configured destination disk with its original identity",
        ));
    }
    crate::filesystem::admit(&volume.path, crate::filesystem::Purpose::Payload)?;
    let available = volume.available_bytes.ok_or_else(|| {
        Error::new(
            "volume_unavailable",
            "connect the configured destination disk with its original identity",
        )
    })?;
    let volume_path = fs::canonicalize(&volume.path).map_err(super::io)?;
    let repo = proposal.review.inventory.source.repo_id.clone();
    let revision = proposal.review.inventory.source.resolved_revision.clone();
    let mut selected = proposal.review.selected_files.clone();
    selected.sort_by(|left, right| left.path.cmp(&right.path));
    let layout = proposal.review.inventory.layout.clone();
    let paths: Vec<&str> = selected.iter().map(|file| file.path.as_str()).collect();
    let selection = adoption::selection_id(&layout, &paths);
    let legacy_published = adoption::publish_dir(&volume_path, &repo, &revision);
    let published = adoption::selection_publish_dir(&volume_path, &repo, &revision, &selection);
    let relative = adoption::selection_relative_dir(&repo, &revision, &selection);
    let copy_root = volume_path.join(".modelprepper-adopt").join(plan_id);
    let reservation = volume_path
        .join(".modelprepper-adopt")
        .join(format!("{plan_id}.reservation.json"));
    check_path(&published)?;
    check_path(&copy_root)?;
    check_path(&reservation)?;
    Ok(Prepared {
        vault_id: status.vault_id,
        plan_id: proposal.plan_id,
        repo,
        revision,
        license_id: proposal.review.inventory.license.license_id.clone(),
        source: proposal.review.inventory.source.clone(),
        selected,
        excluded: proposal.review.excluded_files.clone(),
        payload_bytes: proposal.review.payload_bytes,
        min_free_bytes: proposal.review.min_free_bytes,
        policy_digest: proposal.review.policy_digest.clone(),
        volume_id: proposal.review.volume_id.clone(),
        volume_label: volume.label.clone(),
        volume_path,
        available,
        published,
        legacy_published,
        relative,
        copy_root,
        reservation,
        layout,
        tokenizer_directory: proposal.review.inventory.tokenizer_directory.clone(),
    })
}

fn check_disk(prepared: &Prepared) -> Result<()> {
    let marker = super::read_identity(&prepared.volume_path.join(super::MARKER))?;
    if marker.schema_version != 1
        || marker.vault_id != prepared.vault_id
        || marker.volume_id != prepared.volume_id
        || marker.label != prepared.volume_label
    {
        return Err(Error::new(
            "volume_unavailable",
            "Reconnect the original destination disk before retrying.",
        ));
    }
    Ok(())
}

fn recover(
    prepared: &Prepared,
    catalog: &super::Catalog,
    publication: Publication,
) -> Result<Option<Seal>> {
    // Another writer may have finished the plan (and the owner may have
    // unpinned it) while we were downloading. Never change recorded custody.
    if publication == Publication::Keep
        && adoption::recorded_manifest(catalog, &prepared.plan_id)?.is_some()
    {
        return Err(Error::new(
            "already_preserved",
            "This plan already has a recorded copy. Its protection was not changed.",
        ));
    }
    if directory_exists(&prepared.published)? {
        let bundle_path = prepared.published.join(BUNDLE_NAME);
        if read_bundle(&bundle_path)?.is_none() {
            return Err(Error::new(
                "not_sealed",
                "a renamed directory is not a seal",
            ));
        }
        let (manifest, hashes) =
            verify_and_manifest_selected(&prepared.published, &prepared.selected)?;
        bundle_agrees(&bundle_path, prepared, &hashes)?;
        finish_catalog_with(
            catalog,
            prepared,
            &manifest,
            publication,
            &prepared.relative,
        )?;
        return Ok(Some(view(prepared, prepared.published.clone())));
    }
    if directory_exists(&prepared.legacy_published)? {
        let legacy_bundle = prepared.legacy_published.join(BUNDLE_NAME);
        if let Some(document) = read_bundle(&legacy_bundle)?
            && document.bundle_id == prepared.plan_id
        {
            let (manifest, hashes) =
                verify_and_manifest_selected(&prepared.legacy_published, &prepared.selected)?;
            bundle_agrees(&legacy_bundle, prepared, &hashes)?;
            let legacy_relative = adoption::relative_dir(&prepared.repo, &prepared.revision);
            finish_catalog_with(catalog, prepared, &manifest, publication, &legacy_relative)?;
            return Ok(Some(view(prepared, prepared.legacy_published.clone())));
        }
    }
    Ok(None)
}

fn copy_and_publish(
    config: &Config,
    plan_id: &str,
    kernel: KernelSocketBuffers,
    stage: &RevisionStage,
    stop: Option<SealStop>,
    publication: Publication,
) -> Result<Seal> {
    let catalog = open_catalog(config, false)?;
    let prepared = prepare_locked(&catalog, config, plan_id, kernel)?;
    if let Some(seal) = recover(&prepared, &catalog, publication)? {
        return Ok(seal);
    }
    check_storage_ceiling(&catalog, config, &prepared)?;
    check_bundle_paths(prepared.selected.iter().map(|file| file.path.as_str()))?;
    if !stage.is_staged()? {
        return Err(Error::new(
            "revision_not_staged",
            "the frozen set is not fully staged",
        ));
    }
    if !same_set(stage.files(), &prepared.selected) {
        return Err(Error::new(
            "revision_set_changed",
            "the frozen set does not match this staging directory",
        ));
    }
    reservation_fits(
        prepared.available,
        remaining_copy_bytes(&prepared.copy_root, &prepared.selected)?,
        prepared.min_free_bytes,
    )?;
    write_reservation(&prepared)?;
    if let Some(parent) = prepared.copy_root.parent() {
        fs::create_dir_all(parent).map_err(super::io)?;
        adoption::sync_dir(parent)?;
    }
    let mut hashes = Vec::with_capacity(prepared.selected.len());
    for (index, file) in prepared.selected.iter().enumerate() {
        crate::verify::metadata_nofollow(&prepared.copy_root, &file.path)?;
        let (sha256, sha512) = copy_verified(
            &stage.payload_path(index),
            &crate::verify::local_path(&prepared.copy_root, &file.path),
            file,
        )?;
        hashes.push((file.path.clone(), file.size_bytes, sha256, sha512));
    }
    write_bundle(&prepared, &prepared.copy_root, &hashes)?;
    if let Some(parent) = prepared.published.parent() {
        super::create_dir_all_synced(&prepared.volume_path, parent)?;
    }
    // Rename publishes the whole directory, including leftovers from earlier attempts.
    let mut expected: Vec<_> = prepared
        .selected
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    // A previous keep attempt may have stopped after syncing its pin.
    // Manual publication never accepts a stray staging sidecar.
    if publication == Publication::Keep
        && protect::read_sidecar(&prepared.copy_root, plan_id)?.is_some()
    {
        expected.push(protect::SIDECAR_NAME);
    }
    expected.sort_unstable();
    if super::restore::collect_files(&prepared.copy_root)? != expected {
        return Err(Error::new(
            "unexpected_staging_file",
            format!(
                "staged files differ from the approved selection. Inspect .modelprepper-adopt/{} on the destination volume and move unexpected files aside before retrying",
                prepared.plan_id
            ),
        ));
    }
    if publication == Publication::Keep {
        ensure_keep_sidecar(&prepared.copy_root, &prepared)?;
    }
    if stop == Some(SealStop::BeforeRename) {
        return Err(Error::new("seal_interrupted", "stopped before publication"));
    }
    check_disk(&prepared)?;
    // Recheck the grant right before moving the sealed directory into preserved/.
    grant::current_grant_locked(&catalog, config, plan_id, kernel)?;
    fs::rename(&prepared.copy_root, &prepared.published).map_err(super::io)?;
    if let Some(parent) = prepared.copy_root.parent() {
        adoption::sync_dir(parent)?;
    }
    if let Some(parent) = prepared.published.parent() {
        adoption::sync_dir(parent)?;
    }
    bundle_agrees(&prepared.published.join(BUNDLE_NAME), &prepared, &hashes)?;
    #[cfg(test)]
    crate::fixture::transfer_checkpoint("published");
    if stop == Some(SealStop::BeforeCatalog) {
        return Err(Error::new(
            "seal_interrupted",
            "stopped before the catalog record",
        ));
    }
    finish_catalog(
        &catalog,
        &prepared,
        &prepared.published,
        &prepared.relative,
        &hashes,
        publication,
    )?;
    Ok(view(&prepared, prepared.published.clone()))
}

fn ensure_keep_sidecar(directory: &Path, prepared: &Prepared) -> Result<protect::Sidecar> {
    let plan_id = &prepared.plan_id;
    if let Some(sidecar) = protect::read_sidecar(directory, plan_id)? {
        adoption::sync_dir(directory)?;
        return Ok(sidecar);
    }
    let path = directory.join(protect::SIDECAR_NAME);
    check_path(&path)?;
    if path.try_exists().map_err(super::io)? {
        return Err(conflict());
    }
    let sidecar = protect::Sidecar {
        schema_version: 1,
        plan_id: plan_id.to_owned(),
        reason: String::new(),
        protected_at: i64::try_from(watch::unix_now()?)
            .map_err(|_| Error::new("invalid_clock", "timestamp exceeds catalog range"))?,
    };
    // Never put a temporary pin inside the staged payload. A process
    // killed during write can leave the private scratch file behind, but
    // it cannot be mistaken for a model file or block the next attempt.
    let scratch = prepared.copy_root.parent().ok_or_else(conflict)?;
    super::create_dir_all_synced(&prepared.volume_path, scratch)?;
    protect::write_sidecar_from(directory, &sidecar, scratch)?;
    Ok(sidecar)
}

fn finish_catalog(
    catalog: &super::Catalog,
    prepared: &Prepared,
    published: &Path,
    relative: &str,
    hashes: &[(String, u64, String, String)],
    publication: Publication,
) -> Result<()> {
    let (manifest, fresh) = verify_and_manifest_selected(published, &prepared.selected)?;
    if fresh != hashes {
        return Err(conflict());
    }
    finish_catalog_with(catalog, prepared, &manifest, publication, relative)
}

fn finish_catalog_with(
    catalog: &super::Catalog,
    prepared: &Prepared,
    manifest: &str,
    publication: Publication,
    relative: &str,
) -> Result<()> {
    check_disk(prepared)?;
    match adoption::recorded_manifest(catalog, &prepared.plan_id)? {
        Some(stored) if stored != manifest => return Err(conflict()),
        Some(_) => {}
        None => {
            // Only a newly verified, unrecorded publication can recover its
            // pin from disk. A manual retry can finish an interrupted keep.
            let directory = prepared.volume_path.join(relative);
            let pin = match publication {
                Publication::Keep => {
                    check_bundle_paths(prepared.selected.iter().map(|file| file.path.as_str()))?;
                    Some(ensure_keep_sidecar(&directory, prepared)?)
                }
                Publication::Ordinary => protect::read_sidecar(&directory, &prepared.plan_id)?,
            };
            let tx = catalog.db.unchecked_transaction().map_err(super::db)?;
            adoption::record_custody(
                catalog,
                &adoption::CustodyRecord {
                    plan_id: &prepared.plan_id,
                    repo: &prepared.repo,
                    revision: &prepared.revision,
                    provenance: PROVENANCE_RANGED_HTTPS,
                    volume_label: &prepared.volume_label,
                    relative,
                    manifest,
                },
            )?;
            if let Some(pin) = pin {
                protect::restore_record(&tx, &pin)?;
                if protect::load_sidecar_for(&tx, &prepared.plan_id)? != Some(pin) {
                    return Err(Error::new(
                        "invalid_catalog",
                        "published pin differs from the catalog record",
                    ));
                }
            }
            tx.commit().map_err(super::db)?;
        }
    }
    remove_file_if_present(&prepared.reservation)?;
    if let Some(parent) = prepared.reservation.parent() {
        adoption::sync_dir(parent)?;
    }
    Ok(())
}

/// Seed unstaged files whose exact size and SHA-256 already exist in verified
/// custody bundles on mounted vault volumes. Any mismatch falls back to HTTPS.
fn seed_unstaged_from_custody(
    config: &Config,
    session: &mut RevisionStage,
    files: &[SourceFile],
) -> Result<(usize, u64)> {
    use std::collections::BTreeMap;
    let Ok(catalog) = open_catalog(config, false) else {
        return Ok((0, 0));
    };
    let Ok(status) = super::report(&catalog, config) else {
        return Ok((0, 0));
    };
    let mut stmt = match catalog
        .db
        .prepare(
            "SELECT volume_label, repo_id, resolved_revision, relative_dir, manifest FROM custody ORDER BY plan_id",
        )
    {
        Ok(s) => s,
        Err(_) => return Ok((0, 0)),
    };
    let rows: Vec<(String, String, String, String, String)> = match stmt.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    }) {
        Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
        Err(_) => return Ok((0, 0)),
    };
    drop(stmt);
    drop(catalog);
    if rows.is_empty() {
        return Ok((0, 0));
    }
    let mut by_digest: BTreeMap<(u64, String), Vec<PathBuf>> = BTreeMap::new();
    for (volume_label, repo_id, revision, relative_dir, manifest) in rows {
        let Some(vol) = status
            .volumes
            .iter()
            .find(|v| v.label == volume_label && v.state == "mounted")
        else {
            continue;
        };
        let Ok(base) =
            super::scrub::validated_bundle_dir(&vol.path, &repo_id, &revision, &relative_dir)
        else {
            continue;
        };
        let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&manifest) else {
            continue;
        };
        for entry in entries {
            let (Some(path), Some(size), Some(sha256)) = (
                entry.get("path").and_then(serde_json::Value::as_str),
                entry.get("size_bytes").and_then(serde_json::Value::as_u64),
                entry.get("sha256").and_then(serde_json::Value::as_str),
            ) else {
                continue;
            };
            if crate::validation::validate_file_path(path).is_err() {
                continue;
            }
            if !matches!(crate::verify::metadata_nofollow(&base, path), Ok(Some(meta)) if meta.is_file())
            {
                continue;
            }
            by_digest
                .entry((size, sha256.to_owned()))
                .or_default()
                .push(crate::verify::local_path(&base, path));
        }
    }
    let mut seeded_files = 0usize;
    let mut seeded_bytes = 0u64;
    for (index, file) in files.iter().enumerate() {
        let Some(expected) = file.upstream_hash.as_ref() else {
            continue;
        };
        if expected.algorithm != crate::inventory::HashAlgorithm::Sha256 {
            continue;
        }
        let Some(candidates) = by_digest.get(&(file.size_bytes, expected.value.clone())) else {
            continue;
        };
        for candidate in candidates {
            if session.seed_member_from_path(index, candidate)? {
                seeded_files += 1;
                seeded_bytes = seeded_bytes.saturating_add(file.size_bytes);
                break;
            }
        }
    }
    Ok((seeded_files, seeded_bytes))
}

fn view(prepared: &Prepared, path: PathBuf) -> Seal {
    Seal {
        schema_version: 1,
        status: "sealed",
        plan_id: prepared.plan_id.clone(),
        repo_id: prepared.repo.clone(),
        resolved_revision: prepared.revision.clone(),
        provenance: PROVENANCE_RANGED_HTTPS,
        path,
        file_count: prepared.selected.len(),
        size_bytes: prepared.payload_bytes,
        license_id: prepared.license_id.clone(),
        transfer_authorized: true,
        workspace_bytes: None,
        seeded_files: 0,
        seeded_bytes: 0,
    }
}

fn write_reservation(prepared: &Prepared) -> Result<()> {
    let body = Reservation {
        schema_version: 1,
        plan_id: prepared.plan_id.clone(),
        policy_digest: prepared.policy_digest.clone(),
        volume_id: prepared.volume_id.clone(),
        payload_bytes: prepared.payload_bytes,
        file_count: u64::try_from(prepared.selected.len())
            .map_err(|_| Error::new("size_overflow", "selected file count exceeds u64"))?,
    };
    let bytes = serde_json::to_vec(&body)
        .map_err(|error| Error::new("output_failed", error.to_string()))?;
    if prepared.reservation.exists() {
        let stored = read_capped(&prepared.reservation, RESERVATION_CAP)?;
        if stored != bytes {
            return Err(Error::new(
                "reservation_conflict",
                "the reservation does not match this grant",
            ));
        }
        return Ok(());
    }
    if let Some(parent) = prepared.reservation.parent() {
        fs::create_dir_all(parent).map_err(super::io)?;
    }
    let temporary = prepared.reservation.with_extension("tmp");
    check_path(&temporary)?;
    remove_file_if_present(&temporary)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(super::io)?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(super::io(error));
    }
    drop(file);
    fs::rename(&temporary, &prepared.reservation).map_err(super::io)?;
    if let Some(parent) = prepared.reservation.parent() {
        adoption::sync_dir(parent)?;
    }
    Ok(())
}

fn write_bundle(
    prepared: &Prepared,
    directory: &Path,
    hashes: &[(String, u64, String, String)],
) -> Result<()> {
    let mut files = Vec::with_capacity(hashes.len());
    for ((path, size, sha256, sha512), file) in hashes.iter().zip(&prepared.selected) {
        let upstream_hash = file.upstream_hash.clone().ok_or_else(|| {
            Error::new(
                "missing_hash",
                format!("{} has no upstream identity", file.path),
            )
        })?;
        files.push(BundleFile {
            path: path.clone(),
            size_bytes: *size,
            sha256: sha256.clone(),
            sha512: Some(sha512.clone()),
            upstream_hash: Some(upstream_hash),
        });
    }
    let bytes = encode_verified_bundle(
        &prepared.plan_id,
        &prepared.source,
        &prepared.layout,
        &prepared.license_id,
        BundleContents {
            files,
            excluded: &prepared.excluded,
            policy_paths: policy_paths(&prepared.selected),
            tokenizer_directory: prepared.tokenizer_directory.clone(),
        },
        PROVENANCE_RANGED_HTTPS,
    )?;
    let path = directory.join(BUNDLE_NAME);
    write_staged_manifest(&path, &bytes)?;
    adoption::sync_dir(directory)?;
    Ok(())
}

/// Paths of the publisher terms files in a selected set, in path order.
pub(super) fn policy_paths(files: &[SourceFile]) -> Vec<String> {
    let mut paths = files
        .iter()
        .filter(|file| file.role == crate::inventory::Role::Policy)
        .map(|file| file.path.clone())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

pub(super) fn encode_verified_bundle(
    plan_id: &str,
    source: &Source,
    profile: &str,
    license_id: &str,
    contents: BundleContents<'_>,
    provenance: &str,
) -> Result<Vec<u8>> {
    let document = BundleDocument {
        schema_version: 1,
        bundle_id: plan_id.into(),
        source: source.clone(),
        profile: profile.into(),
        rights: BundleRights {
            license_id: license_id.into(),
            status: "matched".into(),
            policy_paths: contents.policy_paths,
        },
        files: contents.files,
        excluded: contents.excluded.into(),
        dependencies: Vec::new(),
        provenance: provenance.into(),
        tokenizer_directory: contents.tokenizer_directory,
    };
    let mut bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| Error::new("output_failed", error.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > BUNDLE_CAP {
        return Err(Error::new(
            "manifest_too_large",
            "the recovery manifest exceeds its size limit",
        ));
    }
    Ok(bytes)
}

pub(super) fn write_staged_manifest(path: &Path, bytes: &[u8]) -> Result<()> {
    check_path(path)?;
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(super::io(error)),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(super::io)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(super::io)
}

fn remaining_copy_bytes(root: &Path, files: &[SourceFile]) -> Result<u64> {
    let mut remaining = 0_u64;
    for file in files {
        crate::verify::metadata_nofollow(root, &file.path)?;
        let destination = crate::verify::local_path(root, &file.path);
        if adoption::matched_sha256(&destination, file)?.is_none() {
            remaining = remaining.checked_add(file.size_bytes).ok_or_else(|| {
                Error::new("size_overflow", "remaining publication bytes exceed u64")
            })?;
        }
    }
    Ok(remaining)
}

fn copy_verified(from: &Path, to: &Path, file: &SourceFile) -> Result<(String, String)> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(super::io)?;
        adoption::sync_dir(parent)?;
    }
    if let Some(digests) = adoption::matched_digests(to, file)? {
        return Ok(digests);
    }
    match fs::symlink_metadata(to) {
        Ok(meta) => {
            if super::is_link_or_reparse(&meta) || !meta.is_file() {
                return Err(Error::new(
                    "unsafe_vault_path",
                    "staging file cannot replace a link or directory",
                ));
            }
            fs::remove_file(to).map_err(super::io)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(super::io(error)),
    }
    let meta = fs::symlink_metadata(from).map_err(super::io)?;
    if super::is_link_or_reparse(&meta) || !meta.is_file() || meta.len() != file.size_bytes {
        return Err(Error::new(
            "hash_mismatch",
            format!("{} hash_mismatch", file.path),
        ));
    }
    let partial = adoption::partial_path(to);
    check_path(&partial)?;
    remove_file_if_present(&partial)?;
    // Use std::io::copy so Linux kernels apply copy_file_range / CoW reflinks
    // automatically while keeping independent inodes between stage and copy_root.
    let input = File::open(from).map_err(super::io)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(super::io)?;
    let copy_result: std::io::Result<()> = (|| {
        let count = std::io::copy(
            &mut input.take(file.size_bytes.saturating_add(1)),
            &mut output,
        )?;
        if count != file.size_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "size_mismatch",
            ));
        }
        output.sync_all()
    })();
    if let Err(error) = copy_result {
        drop(output);
        let _ = fs::remove_file(&partial);
        if matches!(
            error.kind(),
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
        ) {
            return Err(Error::new(
                "size_mismatch",
                format!("{} size_mismatch", file.path),
            ));
        }
        return Err(super::io(error));
    }
    drop(output);
    fs::rename(&partial, to).map_err(super::io)?;
    if let Some(parent) = to.parent() {
        adoption::sync_dir(parent)?;
    }
    adoption::matched_digests(to, file)?.ok_or_else(|| {
        let _ = fs::remove_file(to);
        Error::new("hash_mismatch", format!("{} hash_mismatch", file.path))
    })
}

type FileDigest = (String, u64, String, String);

fn verify_and_manifest_selected(
    root: &Path,
    files: &[SourceFile],
) -> Result<(String, Vec<FileDigest>)> {
    let computed = crate::integrity::map_bounded(files, 4, |file| {
        crate::verify::metadata_nofollow(root, &file.path)?;
        let path = crate::verify::local_path(root, &file.path);
        let Some((sha256, sha512)) = adoption::matched_digests(&path, file)? else {
            return Err(conflict());
        };
        Ok((file.path.clone(), file.size_bytes, sha256, sha512))
    })?;
    let entries: Vec<_> = computed
        .iter()
        .map(|(path, size, sha256, _)| {
            serde_json::json!({
                "path": path,
                "sha256": sha256,
                "size_bytes": size,
            })
        })
        .collect();
    let manifest = serde_json::to_string(&entries)
        .map_err(|error| Error::new("output_failed", error.to_string()))?;
    Ok((manifest, computed))
}

fn bundle_agrees(
    path: &Path,
    prepared: &Prepared,
    hashes: &[(String, u64, String, String)],
) -> Result<()> {
    let Some(document) = read_bundle(path)? else {
        return Err(Error::new(
            "not_sealed",
            "a renamed directory is not a seal",
        ));
    };
    if document.schema_version != 1
        || document.bundle_id != prepared.plan_id
        || document.source.repo_id != prepared.source.repo_id
        || document.source.resolved_revision != prepared.source.resolved_revision
        || document.files.len() != hashes.len()
        || !(document.provenance.is_empty() || document.provenance == PROVENANCE_RANGED_HTTPS)
    {
        return Err(conflict());
    }
    let mut files = document.files;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    for (file, (path, size, sha256, sha512)) in files.iter().zip(hashes) {
        if file.path != *path
            || file.size_bytes != *size
            || file.sha256 != *sha256
            || file
                .sha512
                .as_deref()
                .is_some_and(|recorded| recorded != sha512)
        {
            return Err(conflict());
        }
    }
    Ok(())
}

pub(crate) fn read_published_bundle(path: &Path) -> Result<PublishedBundle> {
    let bytes = read_capped(path, BUNDLE_CAP)?;
    parse_published_bundle(&bytes)
}

pub(super) fn parse_published_bundle(bytes: &[u8]) -> Result<PublishedBundle> {
    let document: BundleDocument = serde_json::from_slice(bytes)
        .map_err(|_| Error::new("not_sealed", "the bundle manifest is missing or unreadable"))?;
    if document.schema_version != 1 || !hex_len(&document.bundle_id, 64) {
        return Err(Error::new(
            "not_sealed",
            "the bundle manifest is missing or unreadable",
        ));
    }
    if !hex_len(&document.source.resolved_revision, 40) || document.source.repo_id.is_empty() {
        return Err(Error::new(
            "not_sealed",
            "the bundle manifest is missing or unreadable",
        ));
    }
    if document.files.is_empty() || document.files.len() > 1024 {
        return Err(Error::new(
            "not_sealed",
            "the bundle manifest is missing or unreadable",
        ));
    }
    let mut files = Vec::with_capacity(document.files.len());
    for file in document.files {
        if crate::validation::validate_file_path(&file.path).is_err()
            || !hex_len(&file.sha256, 64)
            || file
                .sha512
                .as_deref()
                .is_some_and(|digest| !hex_len(digest, 128))
        {
            return Err(Error::new(
                "not_sealed",
                "the bundle manifest is missing or unreadable",
            ));
        }
        files.push(PublishedFile {
            path: file.path,
            size_bytes: file.size_bytes,
            sha256: file.sha256,
            sha512: file.sha512,
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    if crate::validation::unique_paths(files.iter().map(|file| file.path.as_str())).is_err()
        || check_bundle_paths(files.iter().map(|file| file.path.as_str())).is_err()
    {
        return Err(Error::new(
            "not_sealed",
            "the bundle manifest is missing or unreadable",
        ));
    }
    if !matches!(
        document.provenance.as_str(),
        "" | PROVENANCE_RANGED_HTTPS
            | adoption::PROVENANCE_LOCAL_UPSTREAM
            | super::restore::PROVENANCE_LOCAL_BASELINE
            | super::restore::PROVENANCE_UNRECORDED
    ) {
        return Err(Error::new(
            "not_sealed",
            "the bundle manifest provenance is not supported",
        ));
    }
    Ok(PublishedBundle {
        bundle_id: document.bundle_id,
        repo_id: document.source.repo_id,
        resolved_revision: document.source.resolved_revision,
        profile: document.profile,
        provenance: document.provenance,
        files,
    })
}

fn hex_len(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn read_bundle(path: &Path) -> Result<Option<BundleDocument>> {
    let Ok(bytes) = read_capped(path, BUNDLE_CAP) else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&bytes).ok())
}

pub(super) fn read_capped(path: &Path, cap: u64) -> Result<Vec<u8>> {
    check_path(path)?;
    let meta = fs::symlink_metadata(path).map_err(super::io)?;
    if super::is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > cap {
        return Err(Error::new(
            "not_sealed",
            "a renamed directory is not a seal",
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .map_err(super::io)?
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(super::io)?;
    if bytes.len() as u64 > cap {
        return Err(Error::new(
            "not_sealed",
            "the bundle manifest exceeds its size limit",
        ));
    }
    Ok(bytes)
}

fn same_set(stage: &[SourceFile], selected: &[SourceFile]) -> bool {
    stage.len() == selected.len()
        && stage.iter().zip(selected).all(|(left, right)| {
            left.path == right.path
                && left.size_bytes == right.size_bytes
                && same_hash(&left.upstream_hash, &right.upstream_hash)
        })
}

fn same_hash(left: &Option<UpstreamHash>, right: &Option<UpstreamHash>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.algorithm == right.algorithm && left.value == right.value,
        (None, None) => true,
        _ => false,
    }
}

fn directory_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if super::is_link_or_reparse(&meta) => Err(Error::new(
            "unsafe_path",
            "symlinks and reparse points cannot own vault paths",
        )),
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(conflict()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(super::io(error)),
    }
}

fn available_space_for(path: &Path) -> Result<u64> {
    let probe = if path.exists() {
        path
    } else {
        path.parent().ok_or_else(|| {
            Error::new(
                "unsafe_staging_path",
                "use an absolute staging directory without dot segments",
            )
        })?
    };
    fs4::available_space(probe).map_err(super::io)
}

fn remove_file_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(super::io(error)),
    }
}

fn remove_dir_if_present(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(super::io(error)),
    }
}

fn check_storage_ceiling(
    catalog: &super::Catalog,
    config: &Config,
    prepared: &Prepared,
) -> Result<()> {
    super::restore::check_volume_budget(
        catalog,
        config,
        &prepared.volume_label,
        &prepared.plan_id,
        prepared.payload_bytes,
    )
}

pub(crate) fn checked_stage(config: &Config, stage: &Path) -> Result<PathBuf> {
    if !stage.is_absolute()
        || stage.to_str().is_none()
        || stage.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(Error::new(
            "unsafe_staging_path",
            "use an absolute staging directory without dot segments",
        ));
    }
    let stage = if stage.exists() {
        let meta = fs::symlink_metadata(stage).map_err(super::io)?;
        if super::is_link_or_reparse(&meta) || !meta.is_dir() {
            return Err(Error::new(
                "unsafe_path",
                "staging directory must be a real directory",
            ));
        }
        check_path(stage)?;
        fs::canonicalize(stage).map_err(super::io)?
    } else {
        let parent = stage
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .ok_or_else(|| {
                Error::new(
                    "unsafe_staging_path",
                    "use an absolute staging directory without dot segments",
                )
            })?;
        let name = stage.file_name().ok_or_else(|| {
            Error::new(
                "unsafe_staging_path",
                "use an absolute staging directory without dot segments",
            )
        })?;
        if !parent.exists() {
            return Err(Error::new(
                "path_not_found",
                format!("{}: parent is missing", stage.display()),
            ));
        }
        check_path(parent)?;
        fs::canonicalize(parent).map_err(super::io)?.join(name)
    };
    check_path(&stage)?;
    for managed in std::iter::once(&config.catalog_path)
        .chain(config.volumes.iter().map(|volume| &volume.path))
    {
        let managed = match fs::canonicalize(managed) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => managed.clone(),
            Err(error) => return Err(super::io(error)),
        };
        if crate::config::paths_overlap(&stage, &managed) {
            return Err(Error::new(
                "overlapping_vault_paths",
                "staging directory must be outside the catalog and every vault volume",
            ));
        }
    }
    Ok(stage)
}

fn smaller_range(current: u64, received: u64, floor: u64) -> u64 {
    (current.min(received) / 2).max(floor)
}

fn is_retryable_segment_error(error: &Error) -> bool {
    matches!(
        error.code,
        "source_read_failed"
            | "size_mismatch"
            | "source_unavailable"
            | "source_rate_limited"
            | "source_server_error"
    )
}

fn conflict() -> Error {
    Error::new(
        "destination_conflict",
        "published copy does not match the granted revision",
    )
}

#[cfg(test)]
#[path = "tests/seal.rs"]
mod tests;
