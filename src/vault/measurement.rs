//! Count bytes delivered to the payload reader separately from reserved space.
//! A crash between begin and finish leaves a visible gap. A later retry can
//! settle only its own attempt, never the missing observation.
use super::{Config, Result, db, open_catalog};
use rusqlite::{Connection, params};

#[derive(Debug, Default, serde::Serialize)]
pub struct PayloadReads {
    pub body_bytes: u64,
    pub unfinished_attempts: u64,
}

pub(super) fn begin(config: &Config, week: &str, plan: &str) -> Result<()> {
    let catalog = open_catalog(config, false)?;
    catalog
        .db
        .execute(
            "INSERT INTO payload_reads(period_start, plan_id, body_bytes, pending)
         VALUES (?1, ?2, 0, 1)
         ON CONFLICT(period_start, plan_id) DO UPDATE SET pending=pending+1",
            params![week, plan],
        )
        .map_err(db)?;
    Ok(())
}

pub(super) fn finish(config: &Config, week: &str, plan: &str, bytes: u64) -> Result<()> {
    let catalog = open_catalog(config, false)?;
    let bytes = i64::try_from(bytes).map_err(|_| {
        crate::Error::new(
            "size_overflow",
            "payload measurement exceeds catalog limits",
        )
    })?;
    let changed = catalog
        .db
        .execute(
            "UPDATE payload_reads SET body_bytes=body_bytes+?3, pending=pending-1
         WHERE period_start=?1 AND plan_id=?2 AND pending>0",
            params![week, plan, bytes],
        )
        .map_err(db)?;
    if changed != 1 {
        return Err(crate::Error::new(
            "missing_attempt",
            "missing payload measurement",
        ));
    }
    Ok(())
}

pub(super) fn totals(connection: &Connection) -> Result<PayloadReads> {
    let (bytes, pending): (i64, i64) = connection
        .query_row(
            "SELECT COALESCE(SUM(body_bytes),0), COALESCE(SUM(pending),0) FROM payload_reads",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(db)?;
    let count = |value| {
        u64::try_from(value)
            .map_err(|_| crate::Error::new("invalid_measurement", "negative payload measurement"))
    };
    Ok(PayloadReads {
        body_bytes: count(bytes)?,
        unfinished_attempts: count(pending)?,
    })
}
