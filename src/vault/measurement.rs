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
    let catalog = open_catalog_retrying(config)?;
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
    let catalog = open_catalog_retrying(config)?;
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

fn open_catalog_retrying(config: &Config) -> Result<super::Catalog> {
    let mut attempt = 0u8;
    loop {
        match open_catalog(config, false) {
            Ok(catalog) => return Ok(catalog),
            Err(error) if error.code == "writer_busy" && attempt < 3 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(25 * u64::from(attempt)));
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn totals(connection: &Connection) -> Result<PayloadReads> {
    let mut stmt = connection
        .prepare("SELECT body_bytes, pending FROM payload_reads")
        .map_err(db)?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(db)?;
    let mut total_bytes = 0_u64;
    let mut total_pending = 0_u64;
    let count = |value| {
        u64::try_from(value)
            .map_err(|_| crate::Error::new("invalid_measurement", "negative payload measurement"))
    };
    for row in rows {
        let (bytes, pending) = row.map_err(db)?;
        total_bytes = total_bytes
            .checked_add(count(bytes)?)
            .ok_or_else(|| crate::Error::new("size_overflow", "payload measurement overflow"))?;
        total_pending = total_pending
            .checked_add(count(pending)?)
            .ok_or_else(|| crate::Error::new("size_overflow", "payload measurement overflow"))?;
    }
    Ok(PayloadReads {
        body_bytes: total_bytes,
        unfinished_attempts: total_pending,
    })
}
