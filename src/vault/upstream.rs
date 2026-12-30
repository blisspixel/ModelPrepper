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
    /// `repository_unavailable`, `revision_missing`, `access_restricted`, or `repository_replaced`.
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

impl UpstreamEvent {
    /// An optional extra copy can help while access is uncertain.
    pub fn suggest_backup(&self) -> bool {
        self.open && self.unreplicated_copies > 0
    }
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
    let local: i64 = catalog
        .db
        .query_row(
            "SELECT COUNT(*) FROM custody WHERE LOWER(repo_id) = LOWER(?1)",
            [repo_id],
            |row| row.get(0),
        )
        .map_err(db)?;
    Ok(local as u64)
}

/// Immutable Hub repository identity recorded from resolved metadata.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SourceIdentity {
    pub repo_id: String,
    pub hub_repo_id: Option<String>,
    pub hub_created_at: Option<String>,
    pub updated_at: String,
}

/// Outcome of comparing a newly resolved Hub repository identity against stored records.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum IdentityObservation {
    Unchanged,
    Recorded,
    Renamed { previous_repo_id: String },
    Replaced { detail: String },
}

/// Compare and record a repository's Hub `_id` and `createdAt`. Never deletes,
/// retires, or approves a copy. A replacement records `repository_replaced` and
/// preserves any earlier open events for that repository.
pub(super) fn observe_identity(
    catalog: &Catalog,
    repo_id: &str,
    revision: &str,
    hub_repo_id: Option<&str>,
    hub_created_at: Option<&str>,
    now: u64,
) -> Result<IdentityObservation> {
    if hub_repo_id.is_none() && hub_created_at.is_none() {
        return Ok(IdentityObservation::Unchanged);
    }
    let repo_key = repo_id.to_ascii_lowercase();
    let now_i64 = seconds(now)?;
    if let Some(hub_id) = hub_repo_id {
        let renamed: Option<String> = catalog
            .db
            .query_row(
                "SELECT repo_id FROM source_identities WHERE hub_repo_id = ?1 AND repo_key != ?2 ORDER BY updated_at DESC LIMIT 1",
                params![hub_id, repo_key],
                |r| r.get(0),
            )
            .ok();
        if let Some(previous_repo_id) = renamed {
            upsert_identity(
                catalog,
                &repo_key,
                repo_id,
                hub_repo_id,
                hub_created_at,
                now_i64,
            )?;
            return Ok(IdentityObservation::Renamed { previous_repo_id });
        }
    }
    let existing: Option<(Option<String>, Option<String>)> = catalog
        .db
        .query_row(
            "SELECT hub_repo_id, hub_created_at FROM source_identities WHERE repo_key = ?1",
            [&repo_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    match existing {
        None => {
            upsert_identity(
                catalog,
                &repo_key,
                repo_id,
                hub_repo_id,
                hub_created_at,
                now_i64,
            )?;
            Ok(IdentityObservation::Recorded)
        }
        Some((prev_id, prev_created)) => {
            let id_changed = match (prev_id.as_deref(), hub_repo_id) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            };
            let created_changed = match (prev_created.as_deref(), hub_created_at) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            };
            if id_changed || created_changed {
                let detail = format!(
                    "repository identity changed for {repo_id}: previous id={}, new id={}, previous createdAt={}, new createdAt={}",
                    prev_id.as_deref().unwrap_or("unknown"),
                    hub_repo_id.unwrap_or("unknown"),
                    prev_created.as_deref().unwrap_or("unknown"),
                    hub_created_at.unwrap_or("unknown"),
                );
                record(
                    catalog,
                    repo_id,
                    revision,
                    "repository_replaced",
                    &detail,
                    now,
                )?;
                upsert_identity(
                    catalog,
                    &repo_key,
                    repo_id,
                    hub_repo_id.or(prev_id.as_deref()),
                    hub_created_at.or(prev_created.as_deref()),
                    now_i64,
                )?;
                return Ok(IdentityObservation::Replaced { detail });
            }
            let merged_id = hub_repo_id.or(prev_id.as_deref());
            let merged_created = hub_created_at.or(prev_created.as_deref());
            if prev_id.as_deref() != merged_id || prev_created.as_deref() != merged_created {
                upsert_identity(
                    catalog,
                    &repo_key,
                    repo_id,
                    merged_id,
                    merged_created,
                    now_i64,
                )?;
            }
            Ok(IdentityObservation::Unchanged)
        }
    }
}

fn upsert_identity(
    catalog: &Catalog,
    repo_key: &str,
    repo_id: &str,
    hub_repo_id: Option<&str>,
    hub_created_at: Option<&str>,
    now: i64,
) -> Result<()> {
    catalog
        .db
        .execute(
            "INSERT INTO source_identities (repo_key, repo_id, hub_repo_id, hub_created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(repo_key) DO UPDATE SET
                repo_id = excluded.repo_id,
                hub_repo_id = excluded.hub_repo_id,
                hub_created_at = excluded.hub_created_at,
                updated_at = MAX(updated_at, excluded.updated_at)",
            params![repo_key, repo_id, hub_repo_id, hub_created_at, now],
        )
        .map_err(db)?;
    Ok(())
}

/// Recorded immutable Hub identities ordered by repository id.
pub(super) fn identities(catalog: &Catalog) -> Result<Vec<SourceIdentity>> {
    let has_table: bool = catalog
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='source_identities')",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if !has_table {
        return Ok(Vec::new());
    }
    let mut query = catalog
        .db
        .prepare("SELECT repo_id, hub_repo_id, hub_created_at, updated_at FROM source_identities ORDER BY repo_id")
        .map_err(db)?;
    query
        .query_map([], |row| {
            Ok(SourceIdentity {
                repo_id: row.get(0)?,
                hub_repo_id: row.get(1)?,
                hub_created_at: row.get(2)?,
                updated_at: utc(row.get(3)?),
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)
}

/// Close open records once the publisher serves the same repository and revision again.
/// The record stays, so the copies it protected stay protected.
/// `repository_replaced` events remain open until an operator explicitly clears them.
pub(super) fn clear(catalog: &Catalog, repo_id: &str, revision: &str, now: u64) -> Result<()> {
    let now = seconds(now)?;
    catalog
        .db
        .execute(
            "UPDATE upstream_events SET cleared_at = MAX(?3, last_seen)
             WHERE LOWER(repo_id) = LOWER(?1) AND requested_revision = ?2 AND cleared_at IS NULL
               AND kind != 'repository_replaced'",
            params![repo_id, revision, now],
        )
        .map_err(db)?;
    Ok(())
}

/// Every record, open ones first, then by repository and revision.
pub(super) fn events(catalog: &Catalog) -> Result<Vec<UpstreamEvent>> {
    let mut query = catalog.db.prepare(EVENTS).map_err(db)?;
    read_events(&mut query)
}

// Aggregate before joining events. Multiple revisions and kinds for a repo
// must see the same counts, even if one original has several replicas.
const EVENTS: &str = "
    WITH copies AS (
        SELECT LOWER(c.repo_id) AS repo_key, COUNT(DISTINCT c.plan_id) AS originals,
               COUNT(r.plan_id) AS backups, SUM(r.plan_id IS NULL) AS unreplicated
        FROM custody c LEFT JOIN replicas r ON r.plan_id = c.plan_id
        WHERE LOWER(c.repo_id) IN (SELECT LOWER(repo_id) FROM upstream_events)
        GROUP BY LOWER(c.repo_id)
    )
    SELECT e.repo_id, e.requested_revision, e.kind, e.first_seen, e.last_seen,
           e.observations, e.cleared_at, e.detail, COALESCE(c.originals, 0),
           COALESCE(c.backups, 0), COALESCE(c.unreplicated, 0)
    FROM upstream_events e LEFT JOIN copies c ON c.repo_key = LOWER(e.repo_id)
    ORDER BY e.cleared_at IS NOT NULL, e.repo_id, e.requested_revision, e.kind";

fn read_events(query: &mut rusqlite::Statement<'_>) -> Result<Vec<UpstreamEvent>> {
    query
        .query_map([], |row| {
            let cleared: Option<i64> = row.get(6)?;
            Ok(UpstreamEvent {
                repo_id: row.get(0)?,
                requested_revision: row.get(1)?,
                kind: row.get(2)?,
                first_seen: utc(row.get(3)?),
                last_seen: utc(row.get(4)?),
                observations: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                open: cleared.is_none(),
                cleared_at: cleared.map(utc),
                detail: row.get(7)?,
                local_copies: row.get::<_, i64>(8)? as u64,
                replicas: row.get::<_, i64>(9)? as u64,
                unreplicated_copies: row.get::<_, i64>(10)? as u64,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)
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

pub(super) fn has_gap_table(conn: &Connection) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
        WHERE type='table' AND name='recovery_history_gaps')",
        [],
        |r| r.get(0),
    )
    .map_err(db)
}

/// Older catalogs and vaults without a bundle reconstruction have no annotations.
/// An empty list makes no assertion about access before this catalog existed.
pub(super) fn gaps(db_handle: &Connection) -> Result<Vec<String>> {
    if !has_gap_table(db_handle)? {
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
             FROM upstream_events WHERE LOWER(repo_id) = LOWER(?1)",
            [repo_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(db)?;
    Ok((records > 0).then_some(open > 0))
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

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::StatementStatus;

    #[test]
    fn one_statement_reports_counts_once_per_repo_across_many_events() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE custody(plan_id TEXT PRIMARY KEY, repo_id TEXT);
             CREATE TABLE replicas(plan_id TEXT, volume_label TEXT, PRIMARY KEY(plan_id, volume_label));
             CREATE TABLE upstream_events(repo_id TEXT, requested_revision TEXT, kind TEXT,
                first_seen INTEGER, last_seen INTEGER, observations INTEGER, cleared_at INTEGER,
                detail TEXT, PRIMARY KEY(repo_id, requested_revision, kind));
             INSERT INTO custody VALUES ('a','one'),('b','one'),('c','two');
             INSERT INTO replicas VALUES ('a','left'),('a','right'),('c','left'),('orphan','right');
             WITH RECURSIVE nums(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM nums WHERE n<128)
             INSERT INTO custody SELECT 'other'||n,'unwatched' FROM nums;
             WITH RECURSIVE nums(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM nums WHERE n<128)
             INSERT INTO upstream_events SELECT 'one','rev'||n,'revision_missing',1,2,2,NULL,'' FROM nums;
             INSERT INTO upstream_events VALUES
                ('one','rev1','access_restricted',1,1,1,3,''),
                ('two','main','revision_missing',1,1,1,NULL,''),
                ('zero','main','revision_missing',1,1,1,NULL,'');"
        ).unwrap();
        let mut statement = conn.prepare(EVENTS).unwrap();
        let events = read_events(&mut statement).unwrap();
        assert_eq!(statement.get_status(StatementStatus::Run), 1);
        // A correlated custody scan per event would take over 16,000 steps.
        assert!(statement.get_status(StatementStatus::FullscanStep) < 2_000);
        assert_eq!(events.len(), 131);
        assert!(events[..130].iter().all(|e| e.open));
        assert!(!events[130].open);
        for e in events {
            let expected = match e.repo_id.as_str() {
                "one" => (2, 2, 1),
                "two" => (1, 1, 0),
                "zero" => (0, 0, 0),
                _ => panic!("unexpected repository"),
            };
            assert_eq!(
                (e.local_copies, e.replicas, e.unreplicated_copies),
                expected
            );
        }

        // Case-insensitive repo_id matching connects differing case custody and event rows.
        conn.execute("INSERT INTO custody VALUES ('mix1','One')", [])
            .unwrap();
        let mut mixed_stmt = conn.prepare(EVENTS).unwrap();
        let mixed_events = read_events(&mut mixed_stmt).unwrap();
        let one_ev = mixed_events.iter().find(|e| e.repo_id == "one").unwrap();
        assert_eq!(one_ev.local_copies, 3);
        assert_eq!(one_ev.unreplicated_copies, 2);
        assert_eq!(state(&conn, "ONE").unwrap(), Some(true));
    }
}
