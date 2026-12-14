//! Fixed-size local summary. Never project publisher text or identifiers.
use super::{Config, Result, db, identities, open_catalog, upstream, volume_status};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Brief {
    pub schema_version: u32,
    pub network_contact: bool,
    pub catalog_ready: bool,
    pub recorded_originals: i64,
    pub configured_watches: usize,
    pub pending_reviews: i64,
    pub open_alerts: i64,
    pub latest_open_observation_utc: Option<String>,
    pub history_gaps: i64,
    pub unavailable_volumes: usize,
    pub default_disk: &'static str,
    pub default_free_bytes: Option<u64>,
    pub reserve_bytes: u64,
    pub next: &'static str,
}

pub fn brief(config: &Config) -> Result<Brief> {
    let catalog = open_catalog(config, false)?;
    let owner = identities(&catalog, config)?;
    let mut unavailable_volumes = 0;
    let mut default_disk = "unavailable";
    let mut default_free_bytes = None;
    let reserve_bytes = config.storage.min_free_bytes;
    for (identity, path) in owner.volumes {
        let disk = volume_status(identity, path)?;
        unavailable_volumes += usize::from(disk.state != "mounted");
        if disk.label == config.storage.default_volume {
            default_free_bytes = disk.available_bytes;
            default_disk = match disk.available_bytes {
                None => "unavailable",
                Some(_) if disk.read_only => "read_only",
                Some(bytes) if bytes <= reserve_bytes => "at_or_below_reserve",
                Some(_) => "above_reserve",
            };
        }
    }
    let (recorded_originals, pending_reviews, open_alerts, last) = catalog
        .db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM custody),
                (SELECT COUNT(*) FROM proposals WHERE decision='pending'),
                COUNT(*), MAX(last_seen) FROM upstream_events WHERE cleared_at IS NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, Option<i64>>(3)?)),
        )
        .map_err(db)?;
    let history_gaps = if upstream::has_gap_table(&catalog.db)? {
        catalog
            .db
            .query_row("SELECT COUNT(*) FROM recovery_history_gaps", [], |r| {
                r.get(0)
            })
            .map_err(db)?
    } else {
        0
    };
    let catalog_ready = owner.state == "ready";
    let next = if !catalog_ready || unavailable_volumes > 0 || default_disk != "above_reserve" {
        "Check disk identity, write access and free space with status."
    } else if open_alerts > 0 || history_gaps > 0 {
        "Inspect saved access changes and history gaps with alerts."
    } else if pending_reviews > 0 {
        "Inspect undecided plans with proposals list."
    } else {
        "No outstanding items here. Verify saved files separately."
    };
    Ok(Brief {
        schema_version: 1,
        network_contact: false,
        catalog_ready,
        recorded_originals,
        configured_watches: config.watches.len(),
        pending_reviews,
        open_alerts,
        latest_open_observation_utc: last.map(upstream::utc),
        history_gaps,
        unavailable_volumes,
        default_disk,
        default_free_bytes,
        reserve_bytes,
        next,
    })
}
