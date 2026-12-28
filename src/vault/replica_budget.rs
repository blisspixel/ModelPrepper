//! Size the first additional copy of each original without a recorded replica.
use super::{db, identities, open_catalog};
use crate::{Config, Error, Result, collection::measured_total, present::human_pair, validation};
use serde::Serialize;

const MAX_ORIGINALS: usize = 10_000;
const MAX_MANIFEST_BYTES: i64 = 16 * 1024 * 1024;

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    recorded_originals: usize,
    originals_without_backup: usize,
    originals_without_verified_replica: usize,
    unmeasured_originals: usize,
    known_payload_bytes: u64,
    required_payload_bytes: Option<u64>,
    available_bytes: Option<u64>,
    fits_payload: Option<bool>,
    shortfall_bytes: Option<u64>,
    entries: Vec<Entry>,
    network_contact: bool,
    vault_mutated: bool,
    transfer_authorized: bool,
    payloads_verified: bool,
    physical_independence_checked: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Entry {
    plan_id: String,
    repo_id: String,
    volume_label: String,
    protected: bool,
    original_status: String,
    replica_count: u32,
    verified_replicas: u32,
    damaged_replicas: u32,
    unverified_replicas: u32,
    needs_first_replica: bool,
    payload_bytes: Option<u64>,
}

fn invalid() -> Error {
    Error::new("invalid_catalog", "inconsistent replica budget records")
}

fn measure(manifest: &str) -> Option<u64> {
    // The shared counter accepts [] as an arithmetic zero. Empty custody
    // evidence cannot establish a zero-byte copy.
    if manifest
        .trim_start()
        .strip_prefix('[')?
        .trim_start()
        .starts_with(']')
    {
        return None;
    }
    measured_total(manifest)
}

pub(crate) fn build(config: &Config, available_bytes: Option<u64>) -> Result<Report> {
    let mut config = config.clone();
    config.inspect_only = true;
    let catalog = open_catalog(&config, false)?;
    identities(&catalog, &config)?;
    // Join history only to actual copies on the same volume. Stale history
    // for a different copy cannot provide evidence of a backup.
    let mut query = catalog.db.prepare(
        "WITH counts AS (
            SELECT r.plan_id, COUNT(*) AS copies,
                COUNT(*) FILTER (WHERE h.status = 'verified') AS verified,
                COUNT(*) FILTER (WHERE h.status = 'damaged') AS damaged,
                COUNT(*) FILTER (WHERE v.label IS NULL OR r.volume_label = c.volume_label) AS invalid
            FROM replicas r JOIN custody c ON c.plan_id = r.plan_id
            LEFT JOIN volumes v ON v.label = r.volume_label
            LEFT JOIN verification_history h ON h.copy_kind = 'replica'
                AND h.plan_id = r.plan_id AND h.volume_label = r.volume_label
            GROUP BY r.plan_id
        )
        SELECT CASE WHEN octet_length(c.plan_id) = 64 THEN c.plan_id END,
            CASE WHEN octet_length(c.repo_id) <= 256 THEN c.repo_id END,
            v.label, EXISTS(SELECT 1 FROM protected_plans WHERE plan_id = c.plan_id),
            COALESCE(h.status, 'unverified'), COALESCE(n.copies, 0),
            COALESCE(n.verified, 0), COALESCE(n.damaged, 0), COALESCE(n.invalid, 0),
            CASE WHEN octet_length(c.manifest) <= ?1 THEN c.manifest END
        FROM custody c
        LEFT JOIN volumes v ON v.label = c.volume_label
        LEFT JOIN counts n ON n.plan_id = c.plan_id
        LEFT JOIN verification_history h ON h.copy_kind = 'custody'
            AND h.plan_id = c.plan_id AND h.volume_label = c.volume_label
        ORDER BY c.plan_id"
    ).map_err(db)?;
    let mut rows = query.query([MAX_MANIFEST_BYTES]).map_err(db)?;
    let mut entries = Vec::new();
    let mut known_payload_bytes = 0u64;
    let mut originals_without_backup = 0;
    let mut unmeasured_originals = 0;
    while let Some(row) = rows.next().map_err(db)? {
        if entries.len() >= MAX_ORIGINALS {
            return Err(Error::new(
                "input_too_large",
                "replica budget exceeds 10000 originals",
            ));
        }
        let plan_id: String = row.get(0).map_err(|_| invalid())?;
        validation::validate_hex(&plan_id, 64).map_err(|_| invalid())?;
        let repo_id: String = row.get(1).map_err(|_| invalid())?;
        if validation::normalize_repo(&repo_id).as_ref().ok() != Some(&repo_id)
            || row.get::<_, u32>(8).map_err(db)? != 0
        {
            return Err(invalid());
        }
        let replica_count = row.get::<_, u32>(5).map_err(db)?;
        let verified_replicas = row.get::<_, u32>(6).map_err(db)?;
        let damaged_replicas = row.get::<_, u32>(7).map_err(db)?;
        let payload_bytes = row.get_ref(9).map_err(db)?.as_str().ok().and_then(measure);
        let needs_first_replica = replica_count == 0;
        if needs_first_replica {
            originals_without_backup += 1;
            if let Some(bytes) = payload_bytes {
                known_payload_bytes = known_payload_bytes.checked_add(bytes).ok_or_else(|| {
                    Error::new(
                        "size_overflow",
                        "replica payload total exceeds u64 capacity",
                    )
                })?;
            } else {
                unmeasured_originals += 1;
            }
        }
        entries.push(Entry {
            plan_id,
            repo_id,
            volume_label: row.get(2).map_err(|_| invalid())?,
            protected: row.get(3).map_err(db)?,
            original_status: row.get(4).map_err(db)?,
            replica_count,
            verified_replicas,
            damaged_replicas,
            unverified_replicas: replica_count - verified_replicas - damaged_replicas,
            needs_first_replica,
            payload_bytes,
        });
    }
    let required_payload_bytes = (unmeasured_originals == 0).then_some(known_payload_bytes);
    let budget = required_payload_bytes.zip(available_bytes);
    Ok(Report {
        schema_version: 1,
        recorded_originals: entries.len(),
        originals_without_backup,
        originals_without_verified_replica: entries
            .iter()
            .filter(|e| e.verified_replicas == 0)
            .count(),
        unmeasured_originals,
        known_payload_bytes,
        required_payload_bytes,
        available_bytes,
        fits_payload: budget.map(|(required, available)| required <= available),
        shortfall_bytes: budget.map(|(required, available)| required.saturating_sub(available)),
        entries,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
        payloads_verified: false,
        physical_independence_checked: false,
        workspace_bytes: None,
        guidance: "Catalog estimates only. Check damaged and unverified copies separately. Allow for metadata, staging and reserve on an independent disk.",
    })
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec![
        format!(
            "Replica budget  {} originals, {} without a recorded replica, {} without a verified replica on record",
            report.recorded_originals,
            report.originals_without_backup,
            report.originals_without_verified_replica
        ),
        format!(
            "First replicas  {} measured, {} unmeasured originals",
            human_pair(report.known_payload_bytes),
            report.unmeasured_originals
        ),
    ];
    if let Some(available) = report.available_bytes {
        let verdict = match report.shortfall_bytes {
            Some(0) => "payload fits".into(),
            Some(bytes) => format!("{} short", human_pair(bytes)),
            None => "fit unknown".into(),
        };
        lines.push(format!(
            "Usable payload budget  {}  {verdict}",
            human_pair(available)
        ));
    }
    for row in &report.entries {
        let size = row
            .payload_bytes
            .map(human_pair)
            .unwrap_or_else(|| "unknown".into());
        lines.push(format!(
            "{}  {}  {}  {}  {}{}  replicas {} verified, {} damaged, {} unverified",
            row.plan_id,
            row.repo_id,
            row.volume_label,
            size,
            row.original_status,
            if row.protected { " protected" } else { "" },
            row.verified_replicas,
            row.damaged_replicas,
            row.unverified_replicas
        ));
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
