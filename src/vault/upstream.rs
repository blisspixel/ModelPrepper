//! Dated records of a watched upstream becoming unavailable.
//!
//! A record is evidence that the publisher stopped serving a watched revision
//! to this client. It never deletes, moves or rewrites a local copy. Any local
//! copy of a repository with a record is reported as protected: an upstream
//! that went dark is a reason to keep more copies, never fewer. The record does
//! not say why the upstream changed, and a transport failure is not a record.
use super::{Catalog, db};
use crate::{Error, Result};
use rusqlite::{Connection, params};
use serde::Serialize;

/// The longest detail text kept with a record.
const DETAIL_LIMIT: usize = 300;

/// One recorded loss of upstream access for a watched repository and revision.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct UpstreamEvent {
    pub repo_id: String,
    pub requested_revision: String,
    /// `repository_unavailable`, `revision_missing`, or `access_restricted`.
    pub kind: String,
    /// UTC time of the first observation, `YYYY-MM-DDTHH:MM:SSZ`.
    pub first_seen: String,
    /// UTC time of the latest observation.
    pub last_seen: String,
    pub observations: u64,
    /// True until a later watch resolves the same repository and revision again.
    pub open: bool,
    /// UTC time a later watch resolved it again, when it did.
    pub cleared_at: Option<String>,
    pub detail: String,
    /// Custody rows for this repository, at any revision.
    pub local_copies: u64,
    /// Replica rows for those custody rows.
    pub replicas: u64,
    /// Custody rows for this repository with no replica row.
    pub unreplicated_copies: u64,
}

/// Map a resolution error to a recorded kind. Only answers that come from the
/// publisher itself are records. Transport, rate-limit and server errors are not.
pub(super) fn kind_for(code: &str) -> Option<&'static str> {
    match code {
        "repository_not_found_or_private" => Some("repository_unavailable"),
        "revision_not_found" => Some("revision_missing"),
        "access_restricted" => Some("access_restricted"),
        _ => None,
    }
}

/// Record one observation. Returns the number of local copies of that repository.
pub(super) fn record(
    catalog: &Catalog,
    repo_id: &str,
    revision: &str,
    kind: &str,
    detail: &str,
    now: u64,
) -> Result<u64> {
    let now = seconds(now)?;
    let detail: String = detail.chars().take(DETAIL_LIMIT).collect();
    catalog
        .db
        .execute(
            "INSERT INTO upstream_events
                (repo_id, requested_revision, kind, first_seen, last_seen, observations, cleared_at, detail)
             VALUES (?1, ?2, ?3, ?4, ?4, 1, NULL, ?5)
             ON CONFLICT(repo_id, requested_revision, kind) DO UPDATE SET
                last_seen = MAX(last_seen, excluded.last_seen),
                observations = observations + 1,
                cleared_at = NULL,
                detail = excluded.detail",
            params![repo_id, revision, kind, now, detail],
        )
        .map_err(db)?;
    copies(&catalog.db, repo_id).map(|(local, _, _)| local)
}

/// Close open records once the publisher serves the same repository and revision again.
/// The record stays, so the copies it protected stay protected.
pub(super) fn clear(catalog: &Catalog, repo_id: &str, revision: &str, now: u64) -> Result<()> {
    let now = seconds(now)?;
    catalog
        .db
        .execute(
            "UPDATE upstream_events SET cleared_at = MAX(?3, last_seen)
             WHERE repo_id = ?1 AND requested_revision = ?2 AND cleared_at IS NULL",
            params![repo_id, revision, now],
        )
        .map_err(db)?;
    Ok(())
}

/// Every record, open ones first, then by repository and revision.
pub(super) fn events(catalog: &Catalog) -> Result<Vec<UpstreamEvent>> {
    let mut query = catalog
        .db
        .prepare(
            "SELECT repo_id, requested_revision, kind, first_seen, last_seen, observations, cleared_at, detail
             FROM upstream_events
             ORDER BY cleared_at IS NOT NULL, repo_id, requested_revision, kind",
        )
        .map_err(db)?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, String>(7)?,
            ))
        })
        .map_err(db)?;
    let mut events = Vec::new();
    for row in rows {
        let (repo_id, requested_revision, kind, first, last, observations, cleared, detail) =
            row.map_err(db)?;
        let (local_copies, replicas, unreplicated_copies) = copies(&catalog.db, &repo_id)?;
        events.push(UpstreamEvent {
            repo_id,
            requested_revision,
            kind,
            first_seen: utc(first),
            last_seen: utc(last),
            observations: u64::try_from(observations).unwrap_or(0),
            open: cleared.is_none(),
            cleared_at: cleared.map(utc),
            detail,
            local_copies,
            replicas,
            unreplicated_copies,
        });
    }
    Ok(events)
}

/// A bundle proves file identity, never a complete history of publisher access.
/// Store this optional recovery annotation in the custody transaction. A later
/// watch adds dated observations but cannot fill in the past.
pub(super) fn mark_gap(db_handle: &Connection, repo_id: &str) -> Result<()> {
    db_handle
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS recovery_history_gaps (
                repo_id TEXT PRIMARY KEY CHECK(length(repo_id)>0)
            ) STRICT;",
        )
        .map_err(db)?;
    db_handle
        .execute(
            "INSERT INTO recovery_history_gaps(repo_id) VALUES (?1) ON CONFLICT DO NOTHING",
            [repo_id],
        )
        .map_err(db)?;
    Ok(())
}

/// Older catalogs and vaults without a bundle reconstruction have no annotations.
/// An empty list makes no assertion about access before this catalog existed.
pub(super) fn gaps(db_handle: &Connection) -> Result<Vec<String>> {
    let annotated: bool = db_handle
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
            WHERE type='table' AND name='recovery_history_gaps')",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if !annotated {
        return Ok(Vec::new());
    }
    let mut query = db_handle
        .prepare("SELECT repo_id FROM recovery_history_gaps ORDER BY repo_id")
        .map_err(db)?;
    query
        .query_map([], |r| r.get(0))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)
}

/// Whether any record exists for a repository, and whether one is still open.
pub(super) fn state(db_handle: &Connection, repo_id: &str) -> Result<Option<bool>> {
    let (records, open): (i64, i64) = db_handle
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(cleared_at IS NULL), 0)
             FROM upstream_events WHERE repo_id = ?1",
            [repo_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(db)?;
    Ok((records > 0).then_some(open > 0))
}

fn copies(db_handle: &Connection, repo_id: &str) -> Result<(u64, u64, u64)> {
    let (local, replicas, unreplicated): (i64, i64, i64) = db_handle
        .query_row(
            "SELECT (SELECT COUNT(*) FROM custody WHERE repo_id = ?1),
                    (SELECT COUNT(*) FROM replicas JOIN custody ON custody.plan_id = replicas.plan_id
                     WHERE custody.repo_id = ?1),
                    (SELECT COUNT(*) FROM custody WHERE repo_id = ?1 AND NOT EXISTS
                        (SELECT 1 FROM replicas WHERE replicas.plan_id = custody.plan_id))",
            [repo_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(db)?;
    let count = |value: i64| u64::try_from(value).unwrap_or(0);
    Ok((count(local), count(replicas), count(unreplicated)))
}

fn seconds(now: u64) -> Result<i64> {
    i64::try_from(now).map_err(|_| Error::new("invalid_clock", "the clock is out of range"))
}

/// `YYYY-MM-DDTHH:MM:SSZ` for seconds since 1970-01-01 UTC.
pub(super) fn utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = super::watch::civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}
