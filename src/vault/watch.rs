//! One bounded pass over the configured watches.
//! A new commit becomes a new plan. Older revisions stay. A fetch happens only
//! inside a current grant and the configured UTC-week byte ceiling.
use super::{grant, open_catalog, review, seal, upstream};
use crate::{Config, Error, Result, hub::Resolution, transfer::KernelSocketBuffers};
use rusqlite::OptionalExtension;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One repository and requested revision, as stored.
type SourceKey = (String, String);

/// What one pass already learned about each source. Two watches of one
/// repository and revision (an original and a quant) resolve once, and the
/// upstream event is recorded or cleared once per pass.
#[derive(Default)]
struct Pass {
    resolved: BTreeMap<SourceKey, std::result::Result<Resolution, (&'static str, String)>>,
    recorded: BTreeMap<SourceKey, std::result::Result<u64, &'static str>>,
    cleared: BTreeSet<SourceKey>,
}

impl Pass {
    fn resolve(
        &mut self,
        key: &SourceKey,
        watch: &crate::config::Watch,
        resolve: &mut impl FnMut(&str, &str) -> Result<Resolution>,
    ) -> Result<Resolution> {
        if !self.resolved.contains_key(key) {
            let outcome = resolve(&watch.repo_id, &watch.revision)
                .map_err(|error| (error.code, error.message));
            self.resolved.insert(key.clone(), outcome);
        }
        match &self.resolved[key] {
            Ok(resolved) => Ok(Resolution {
                schema_version: resolved.schema_version,
                mode: resolved.mode,
                transfer_authorized: resolved.transfer_authorized,
                inventory: resolved.inventory.clone(),
                evidence: resolved.evidence.clone(),
                terms_not_captured: resolved.terms_not_captured.clone(),
                hub_repo_id: resolved.hub_repo_id.clone(),
                hub_created_at: resolved.hub_created_at.clone(),
            }),
            Err((code, message)) => Err(Error::new(code, message.clone())),
        }
    }
}

/// Injected clock and transfer client. Production measures the kernel once.
pub(crate) struct WatchIo<'a> {
    pub now: u64,
    pub http: &'a crate::http::Http,
    pub base: &'a str,
    pub kernel: KernelSocketBuffers,
    pub stop: Option<seal::SealStop>,
    pub segment_bytes: u64,
    pub max_segment_retries: usize,
    pub retry_backoff: Duration,
}

/// One pass over the configured watches. This is not a scheduler.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct WatchReport {
    pub schema_version: u32,
    /// False when any source or transfer failed. Proposals and budget pauses are normal.
    pub ok: bool,
    pub status: &'static str,
    pub period_start: String,
    pub charged_bytes: u64,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
    pub entries: Vec<WatchEntry>,
}

/// What one configured watch did on this pass.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct WatchEntry {
    pub repo_id: String,
    pub requested_revision: String,
    pub resolved_revision: Option<String>,
    pub plan_id: Option<String>,
    pub action: &'static str,
    pub detail: String,
    /// Set when the publisher itself reported the repository or revision unavailable.
    /// A transport or server failure leaves this null.
    pub upstream_event: Option<&'static str>,
    /// Local copies of this repository kept protected by that event. Null without one.
    pub protected_copies: Option<u64>,
    /// The watch's own file profile, when it differs from the vault default or
    /// names files. Absent for a default watch, so its output is unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_profile: Option<String>,
    /// GGUF paths the watch keeps. Absent when none are named.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selection: Vec<String>,
}

pub fn run_watches(config: &Config, stage: &Path) -> Result<WatchReport> {
    let now = unix_now()?;
    // An empty list does not open a socket and does not need a vault.
    if config.watches.is_empty() {
        return Ok(report(
            week_start(i64::try_from(now).unwrap_or(i64::MAX)),
            0,
            Vec::new(),
        ));
    }
    let kernel = crate::buffers::measure_kernel_socket_buffers()?;
    let http = crate::http::Http::routed(config.proxy())?;
    run_with(
        config,
        stage,
        |repo, revision| crate::hub::resolve_with(&http, "https://huggingface.co", repo, revision),
        &WatchIo {
            now,
            http: &http,
            base: "https://huggingface.co",
            kernel,
            stop: None,
            segment_bytes: seal::FETCH_SEGMENT_BYTES,
            max_segment_retries: seal::DEFAULT_SEGMENT_RETRIES,
            retry_backoff: seal::DEFAULT_RETRY_BACKOFF,
        },
    )
}

pub(crate) fn run_with(
    config: &Config,
    stage: &Path,
    mut resolve: impl FnMut(&str, &str) -> Result<Resolution>,
    io: &WatchIo<'_>,
) -> Result<WatchReport> {
    let period_start = week_start(i64::try_from(io.now).unwrap_or(i64::MAX));
    if config.watches.is_empty() {
        return Ok(report(period_start, 0, Vec::new()));
    }
    // Reject a bad stage before any watch contacts the publisher.
    let stage = seal::checked_stage(config, stage)?;
    let mut entries = Vec::with_capacity(config.watches.len());
    let mut pass = Pass::default();
    for watch in &config.watches {
        let mut done = one_watch(config, &stage, watch, &mut resolve, &mut pass, io)?;
        // Two watches of one repository and revision differ only in these.
        (done.files_profile, done.selection) = watch.file_choice().normalized(config);
        entries.push(done);
    }
    let charged = period_total(config, &period_start)?;
    Ok(report(period_start, charged, entries))
}

fn one_watch(
    config: &Config,
    stage: &Path,
    watch: &crate::config::Watch,
    resolve: &mut impl FnMut(&str, &str) -> Result<Resolution>,
    pass: &mut Pass,
    io: &WatchIo<'_>,
) -> Result<WatchEntry> {
    let repo_id = watch.repo_id.clone();
    let requested = watch.revision.clone();
    let key = (canonical(watch)?, watch.revision.clone());
    let resolved = match pass.resolve(&key, watch, resolve) {
        Ok(resolved) => resolved,
        Err(error) => {
            let action = source_action(&error)?;
            let mut failed = entry(repo_id, requested, None, None, action, error.message);
            if let Some(kind) = upstream::kind_for(error.code) {
                failed.upstream_event = Some(kind);
                // Recording is best effort: a busy or unready catalog keeps this entry
                // and the rest of the pass, and the next pass records it again.
                let recorded = match pass.recorded.get(&key) {
                    Some(recorded) => *recorded,
                    None => {
                        let recorded = record_event(config, watch, kind, &failed.detail, io.now)
                            .map_err(|error| error.code);
                        pass.recorded.insert(key.clone(), recorded);
                        recorded
                    }
                };
                match recorded {
                    Ok(copies) => failed.protected_copies = Some(copies),
                    Err(code) => {
                        failed.detail = format!(
                            "{}; the upstream event was not recorded ({code})",
                            failed.detail
                        );
                    }
                }
            }
            return Ok(failed);
        }
    };
    let resolved_revision = resolved.inventory.source.resolved_revision.clone();
    if !resolved.inventory.complete {
        return Ok(entry(
            repo_id,
            requested,
            Some(resolved_revision),
            None,
            "partial",
            "the upstream listing is incomplete and was not saved".into(),
        ));
    }
    let mut identity_note = None;
    let mut identity_replaced = false;
    let proposal = {
        let catalog = open_catalog(config, false)?;
        let current = super::report(&catalog, config)?;
        if current.state != "ready" {
            return Err(Error::new(
                "vault_not_ready",
                "finish vault initialization before running watches",
            ));
        }
        let volume = current
            .volumes
            .iter()
            .find(|volume| volume.label == config.storage.default_volume)
            .ok_or_else(|| Error::new("invalid_config", "default volume not found"))?;
        if pass.cleared.insert(key.clone()) {
            match upstream::observe_identity(
                &catalog,
                &key.0,
                &key.1,
                resolved.hub_repo_id.as_deref(),
                resolved.hub_created_at.as_deref(),
                io.now,
            )? {
                upstream::IdentityObservation::Renamed { previous_repo_id } => {
                    identity_note = Some(format!(
                        "repository id matches previously watched {previous_repo_id} (renamed)"
                    ));
                }
                upstream::IdentityObservation::Replaced { detail } => {
                    identity_replaced = true;
                    identity_note = Some(detail);
                }
                upstream::IdentityObservation::Unchanged
                | upstream::IdentityObservation::Recorded => {}
            }
            if !identity_replaced {
                upstream::clear(&catalog, &key.0, &key.1, io.now)?;
            }
        }
        let available = volume.available_bytes.ok_or_else(|| {
            Error::new(
                "volume_unavailable",
                "connect the configured destination disk with its original identity",
            )
        })?;
        review::save_choosing(
            &catalog,
            config,
            resolved,
            (current.vault_id, volume.volume_id.clone(), available),
            &watch.file_choice(),
        )?
    };
    let plan_id = proposal.plan_id.clone();
    if identity_replaced {
        let mut replaced = entry(
            repo_id,
            requested,
            Some(resolved_revision),
            Some(plan_id),
            "partial",
            identity_note.unwrap_or_else(|| "repository identity changed".into()),
        );
        replaced.upstream_event = Some("repository_replaced");
        return Ok(replaced);
    }
    if proposal.decision == review::Decision::Rejected {
        return Ok(entry(
            repo_id,
            requested,
            Some(resolved_revision),
            Some(plan_id),
            "rejected",
            "this revision was rejected, so nothing was fetched".into(),
        ));
    }
    if let Some(held) = preserved(config, &proposal)? {
        let detail = if held == plan_id {
            "the revision is already sealed".to_owned()
        } else {
            format!(
                "the same files of this commit are already preserved under plan {}; a new review of the same files does not need a new copy",
                &held[..12]
            )
        };
        return Ok(entry(
            repo_id,
            requested,
            Some(resolved_revision),
            Some(plan_id),
            "unchanged",
            detail,
        ));
    }
    if sealed(config, &plan_id)? {
        return Ok(entry(
            repo_id,
            requested,
            Some(resolved_revision),
            Some(plan_id),
            "unchanged",
            "the revision is already sealed".into(),
        ));
    }
    match grant::current_grant_with(config, &plan_id, io.kernel) {
        Ok(_) => {}
        Err(error) if error.code == "grant_not_recorded" => {
            return Ok(entry(
                repo_id,
                requested,
                Some(resolved_revision),
                Some(plan_id),
                "proposed",
                match identity_note {
                    Some(note) => format!("no current grant, so nothing was fetched; {note}"),
                    None => "no current grant, so nothing was fetched".into(),
                },
            ));
        }
        Err(error) if error.code == "grant_dropped" => {
            return Ok(entry(
                repo_id,
                requested,
                Some(resolved_revision),
                Some(plan_id),
                "proposed",
                error.message,
            ));
        }
        Err(error) => return Err(error),
    }
    if let Err(error) = seal::fetch_in_period(config, &plan_id, stage, io) {
        return Ok(entry(
            repo_id,
            requested,
            Some(resolved_revision),
            Some(plan_id),
            if matches!(
                error.code,
                "period_budget_exhausted" | "download_window_closed"
            ) {
                "paused"
            } else {
                "fetch_failed"
            },
            error.message,
        ));
    }
    Ok(entry(
        repo_id,
        requested,
        Some(resolved_revision),
        Some(plan_id),
        "fetched",
        "sealed inside the current grant".into(),
    ))
}

/// The stored repository spelling, so events match custody rows.
fn canonical(watch: &crate::config::Watch) -> Result<String> {
    crate::validation::normalize_repo(&watch.repo_id)
}

fn record_event(
    config: &Config,
    watch: &crate::config::Watch,
    kind: &str,
    detail: &str,
    now: u64,
) -> Result<u64> {
    let repo_id = canonical(watch)?;
    let catalog = open_catalog(config, false)?;
    upstream::record(&catalog, &repo_id, &watch.revision, kind, detail, now)
}

fn source_action(error: &Error) -> Result<&'static str> {
    Ok(match error.code {
        "revision_not_found" => "source_missing",
        "repository_not_found_or_private"
        | "access_restricted"
        | "source_status"
        | "source_rate_limited"
        | "source_server_error" => "access_failed",
        "invalid_source_metadata"
        | "source_identity_changed"
        | "invalid_layout"
        | "invalid_license_encoding"
        | "unsupported_object_format" => "partial",
        _ => return Err(Error::new(error.code, error.message.clone())),
    })
}

fn entry(
    repo_id: String,
    requested_revision: String,
    resolved_revision: Option<String>,
    plan_id: Option<String>,
    action: &'static str,
    detail: String,
) -> WatchEntry {
    WatchEntry {
        repo_id,
        requested_revision,
        resolved_revision,
        plan_id,
        action,
        detail,
        upstream_event: None,
        protected_copies: None,
        files_profile: None,
        selection: Vec::new(),
    }
}

fn report(period_start: String, charged_bytes: u64, entries: Vec<WatchEntry>) -> WatchReport {
    let ok = entries.iter().all(|entry| {
        matches!(
            entry.action,
            "fetched" | "unchanged" | "proposed" | "paused" | "rejected"
        )
    });
    WatchReport {
        schema_version: 1,
        ok,
        status: if ok { "watched" } else { "watch_failed" },
        period_start,
        charged_bytes,
        transfer_authorized: false,
        workspace_bytes: None,
        entries,
    }
}

fn preserved(config: &Config, proposal: &review::Proposal) -> Result<Option<String>> {
    let catalog = open_catalog(config, false)?;
    let source = &proposal.review.inventory.source;
    let paths: Vec<&str> = proposal
        .review
        .selected_files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    super::adoption::preserved_as(
        &catalog,
        &super::adoption::config_volumes(config),
        &source.repo_id,
        &source.resolved_revision,
        &paths,
    )
}

fn sealed(config: &Config, plan_id: &str) -> Result<bool> {
    let catalog = open_catalog(config, false)?;
    let count: i64 = catalog
        .db
        .query_row(
            "SELECT COUNT(*) FROM custody WHERE plan_id=?1",
            [plan_id],
            |row| row.get(0),
        )
        .map_err(super::db)?;
    Ok(count > 0)
}

fn charge_fits(charged: u64, payload: u64, ceiling: u64) -> Result<bool> {
    let next = charged
        .checked_add(payload)
        .ok_or_else(|| Error::new("size_overflow", "period charges exceed u64 capacity"))?;
    Ok(next <= ceiling)
}

fn period_total(config: &Config, period_start: &str) -> Result<u64> {
    let catalog = open_catalog(config, false)?;
    ledger_total(&catalog.db, period_start)
}

pub(super) fn ledger_total(db: &rusqlite::Connection, period_start: &str) -> Result<u64> {
    let mut stmt = db
        .prepare("SELECT payload_bytes FROM period_charges WHERE period_start=?1")
        .map_err(super::db)?;
    let rows = stmt
        .query_map([period_start], |row| row.get::<_, i64>(0))
        .map_err(super::db)?;
    let mut total = 0_u64;
    for row in rows {
        let value = row.map_err(super::db)?;
        let bytes = u64::try_from(value)
            .map_err(|_| Error::new("size_overflow", "period charges exceed u64"))?;
        total = total
            .checked_add(bytes)
            .ok_or_else(|| Error::new("size_overflow", "period charges exceed u64"))?;
    }
    Ok(total)
}

#[cfg(test)]
pub(super) fn reserve_charge(
    config: &Config,
    period_start: &str,
    plan_id: &str,
    payload: u64,
    ceiling: u64,
) -> Result<bool> {
    let bytes = i64::try_from(payload)
        .map_err(|_| Error::new("size_overflow", "payload does not fit in the period ledger"))?;
    let mut catalog = open_catalog(config, false)?;
    let transaction = catalog
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(super::db)?;
    let previous: Option<i64> = transaction
        .query_row(
            "SELECT payload_bytes FROM period_charges WHERE period_start=?1 AND plan_id=?2",
            rusqlite::params![period_start, plan_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(super::db)?;
    if previous.is_some_and(|previous| previous != bytes) {
        return Err(Error::new(
            "period_charge_changed",
            "the reserved payload size changed",
        ));
    }
    let additional = if previous.is_some() { 0 } else { payload };
    if !charge_fits(
        ledger_total(&transaction, period_start)?,
        additional,
        ceiling,
    )? {
        return Ok(false);
    }
    transaction
        .execute(
            "INSERT INTO period_charges (period_start, plan_id, payload_bytes) VALUES (?1,?2,?3)
             ON CONFLICT(period_start, plan_id) DO NOTHING",
            rusqlite::params![period_start, plan_id, bytes],
        )
        .map_err(super::db)?;
    transaction.commit().map_err(super::db)?;
    Ok(true)
}

/// Reserve `remaining_bytes` for `plan_id` in `period_start`.
///
/// Within the same UTC week, an already-recorded reservation covers retries as
/// long as `remaining_bytes` did not grow past the recorded reservation.
/// Across a week boundary (no row in `period_start` yet), only the uncommitted
/// remaining payload is reserved against the new week's ceiling.
pub(super) fn reserve_remaining_charge(
    config: &Config,
    period_start: &str,
    plan_id: &str,
    remaining_bytes: u64,
    ceiling: u64,
) -> Result<bool> {
    let bytes = i64::try_from(remaining_bytes)
        .map_err(|_| Error::new("size_overflow", "payload does not fit in the period ledger"))?;
    let mut catalog = open_catalog(config, false)?;
    let transaction = catalog
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(super::db)?;
    let previous: Option<i64> = transaction
        .query_row(
            "SELECT payload_bytes FROM period_charges WHERE period_start=?1 AND plan_id=?2",
            rusqlite::params![period_start, plan_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(super::db)?;
    if let Some(prev) = previous {
        if bytes > prev {
            return Err(Error::new(
                "period_charge_changed",
                "the reserved payload size changed",
            ));
        }
        return charge_fits(ledger_total(&transaction, period_start)?, 0, ceiling);
    }
    if !charge_fits(
        ledger_total(&transaction, period_start)?,
        remaining_bytes,
        ceiling,
    )? {
        return Ok(false);
    }
    transaction
        .execute(
            "INSERT INTO period_charges (period_start, plan_id, payload_bytes) VALUES (?1,?2,?3)
             ON CONFLICT(period_start, plan_id) DO NOTHING",
            rusqlite::params![period_start, plan_id, bytes],
        )
        .map_err(super::db)?;
    transaction.commit().map_err(super::db)?;
    Ok(true)
}

pub(crate) fn unix_now() -> Result<u64> {
    unix_now_from(SystemTime::now())
}

pub(super) fn unix_now_from(now: SystemTime) -> Result<u64> {
    now.duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|_| {
            Error::new(
                "invalid_clock",
                "system clock is before 1970-01-01T00:00:00Z",
            )
        })
}

/// Monday of the UTC week containing `unix_secs`, as `YYYY-MM-DD`.
pub(super) fn week_start(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    // 1970-01-01 was a Thursday. Monday of that week is three days earlier.
    let since_monday = (days + 3).rem_euclid(7);
    let (year, month, day) = civil_from_days(days - since_monday);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`. `days` is the day count since 1970-01-01.
pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day)
}

#[cfg(test)]
#[path = "tests/watch.rs"]
mod tests;
