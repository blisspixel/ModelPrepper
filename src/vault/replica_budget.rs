//! Size first copies and full replacements for gaps in verified replica coverage.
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
    #[serde(flatten)]
    first_copy_budget: Estimate,
    verified_replica_budget: Estimate,
    open_alert_originals_without_backup: usize,
    open_alert_budget: Estimate,
    suggested_plan_ids: Option<Vec<String>>,
    available_bytes: Option<u64>,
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
struct Estimate {
    unmeasured_originals: usize,
    known_payload_bytes: u64,
    required_payload_bytes: Option<u64>,
    fits_payload: Option<bool>,
    shortfall_bytes: Option<u64>,
}

impl Estimate {
    fn from_entries<'a>(
        entries: impl Iterator<Item = &'a Entry>,
        available_bytes: Option<u64>,
    ) -> Result<Self> {
        let mut known_payload_bytes = 0u64;
        let mut unmeasured_originals = 0;
        for entry in entries {
            if let Some(bytes) = entry.payload_bytes {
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
        let required_payload_bytes = (unmeasured_originals == 0).then_some(known_payload_bytes);
        let budget = required_payload_bytes.zip(available_bytes);
        Ok(Self {
            unmeasured_originals,
            known_payload_bytes,
            required_payload_bytes,
            fits_payload: budget.map(|(required, available)| required <= available),
            shortfall_bytes: budget.map(|(required, available)| required.saturating_sub(available)),
        })
    }

    fn describe(&self, available_bytes: Option<u64>) -> String {
        let mut description = format!(
            "{} measured, {} unmeasured originals",
            human_pair(self.known_payload_bytes),
            self.unmeasured_originals
        );
        if available_bytes.is_some() {
            let verdict = match self.shortfall_bytes {
                Some(0) => "payload fits".into(),
                Some(bytes) => format!("{} short", human_pair(bytes)),
                None => "fit unknown".into(),
            };
            description.push_str(&format!(", {verdict}"));
        }
        description
    }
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
    latest_verified_replica_volume: Option<String>,
    latest_verified_replica_at: Option<String>,
    damaged_replicas: u32,
    unverified_replicas: u32,
    needs_first_replica: bool,
    open_repository_alert: bool,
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
    // The catalog constrains unique text IDs, but different spellings of
    // the same UUID cannot establish distinct volume identities.
    let mut ids = std::collections::HashSet::new();
    for (volume, _) in identities(&catalog, &config)?.volumes {
        if !ids.insert(uuid::Uuid::parse_str(&volume.volume_id).map_err(|_| invalid())?) {
            return Err(invalid());
        }
    }
    // Join history only to actual copies on the same volume. Stale history
    // for a different copy cannot provide evidence of a backup.
    let mut query = catalog.db.prepare(
        "WITH placements AS (
            SELECT r.plan_id, r.volume_label, h.status, h.last_verified_at,
                v.label IS NULL OR r.volume_label = c.volume_label AS invalid,
                ROW_NUMBER() OVER (PARTITION BY r.plan_id ORDER BY
                    CASE WHEN h.status = 'verified' THEN h.last_verified_at END DESC,
                    r.volume_label) AS position
            FROM replicas r JOIN custody c ON c.plan_id = r.plan_id
            LEFT JOIN volumes v ON v.label = r.volume_label
            LEFT JOIN verification_history h ON h.copy_kind = 'replica'
                AND h.plan_id = r.plan_id AND h.volume_label = r.volume_label
        ), counts AS (
            SELECT plan_id, COUNT(*) AS copies,
                COUNT(*) FILTER (WHERE status = 'verified') AS verified,
                COUNT(*) FILTER (WHERE status = 'damaged') AS damaged,
                COUNT(*) FILTER (WHERE invalid) AS invalid,
                MAX(volume_label) FILTER (WHERE status = 'verified' AND position = 1) AS latest_volume,
                MAX(last_verified_at) FILTER (WHERE status = 'verified') AS latest_at
            FROM placements GROUP BY plan_id
        )
        SELECT CASE WHEN octet_length(c.plan_id) = 64 THEN c.plan_id END,
            CASE WHEN octet_length(c.repo_id) <= 256 THEN c.repo_id END,
            v.label, EXISTS(SELECT 1 FROM protected_plans WHERE plan_id = c.plan_id),
            COALESCE(h.status, 'unverified'), COALESCE(n.copies, 0),
            COALESCE(n.verified, 0), COALESCE(n.damaged, 0), COALESCE(n.invalid, 0),
            CASE WHEN octet_length(c.manifest) <= ?1 THEN c.manifest END,
            n.latest_volume, n.latest_at,
            LOWER(c.repo_id) IN (SELECT LOWER(repo_id) FROM upstream_events WHERE cleared_at IS NULL)
        FROM custody c
        LEFT JOIN volumes v ON v.label = c.volume_label
        LEFT JOIN counts n ON n.plan_id = c.plan_id
        LEFT JOIN verification_history h ON h.copy_kind = 'custody'
            AND h.plan_id = c.plan_id AND h.volume_label = c.volume_label
        ORDER BY c.plan_id"
    ).map_err(db)?;
    let mut rows = query.query([MAX_MANIFEST_BYTES]).map_err(db)?;
    let mut entries = Vec::new();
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
        entries.push(Entry {
            plan_id,
            repo_id,
            volume_label: row.get(2).map_err(|_| invalid())?,
            protected: row.get(3).map_err(db)?,
            original_status: row.get(4).map_err(db)?,
            replica_count,
            verified_replicas,
            latest_verified_replica_volume: row.get(10).map_err(db)?,
            latest_verified_replica_at: row
                .get::<_, Option<i64>>(11)
                .map_err(db)?
                .map(super::upstream::utc),
            damaged_replicas,
            unverified_replicas: replica_count - verified_replicas - damaged_replicas,
            needs_first_replica: replica_count == 0,
            open_repository_alert: row.get(12).map_err(db)?,
            payload_bytes,
        });
    }
    let missing = entries.iter().filter(|e| e.needs_first_replica);
    let without_verified = entries.iter().filter(|e| e.verified_replicas == 0);
    // Alerts are repository-wide signals. They do not establish which
    // particular stored revisions remain available.
    let affected = missing.clone().filter(|e| e.open_repository_alert);
    let suggested_plan_ids = available_bytes.map(|mut left| {
        let mut candidates: Vec<_> = affected
            .clone()
            .filter(|e| e.original_status == "verified")
            .filter_map(|e| Some((e.payload_bytes?, &e.plan_id)))
            .collect();
        candidates.sort_unstable();
        let mut ids = Vec::new();
        for (bytes, id) in candidates {
            if bytes > left {
                break;
            }
            left -= bytes;
            ids.push(id.clone());
        }
        ids
    });
    Ok(Report {
        schema_version: 1,
        recorded_originals: entries.len(),
        originals_without_backup: missing.clone().count(),
        originals_without_verified_replica: without_verified.clone().count(),
        first_copy_budget: Estimate::from_entries(missing, available_bytes)?,
        verified_replica_budget: Estimate::from_entries(without_verified, available_bytes)?,
        open_alert_originals_without_backup: affected.clone().count(),
        open_alert_budget: Estimate::from_entries(affected, available_bytes)?,
        suggested_plan_ids,
        available_bytes,
        entries,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
        payloads_verified: false,
        physical_independence_checked: false,
        workspace_bytes: None,
        guidance: "One local copy is the default. Backups are optional. Check damaged and unverified copies separately. Allow for metadata, staging and reserve on an independent disk.",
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
            "First replicas  {}",
            report.first_copy_budget.describe(report.available_bytes)
        ),
        format!(
            "One full copy per original lacking a verified replica  {}",
            report
                .verified_replica_budget
                .describe(report.available_bytes)
        ),
    ];
    if let Some(available) = report.available_bytes {
        lines.push(format!("Usable payload budget  {}", human_pair(available)));
    }
    if report.open_alert_originals_without_backup > 0 {
        lines.push(format!(
            "Optional first backups for repositories with open access alerts  {} originals, {}",
            report.open_alert_originals_without_backup,
            report.open_alert_budget.describe(report.available_bytes)
        ));
        match &report.suggested_plan_ids {
            None => lines
                .push("Use --available-bytes to see which verified originals fit together.".into()),
            Some(ids) if ids.is_empty() => lines.push(
                "No verified, measured alert candidates fit this allowance. Keep the originals."
                    .into(),
            ),
            Some(ids) => {
                lines.push(
                    "Optional subset within allowance, smallest verified originals first".into(),
                );
                for id in ids {
                    // The catalog query returns entries in plan ID order.
                    if let Ok(index) = report.entries.binary_search_by(|e| e.plan_id.cmp(id)) {
                        let entry = &report.entries[index];
                        if let Some(bytes) = entry.payload_bytes {
                            lines.push(format!("  {}  {}  {id}", entry.repo_id, human_pair(bytes)));
                        }
                    }
                }
            }
        }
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
        if let (Some(volume), Some(time)) = (
            &row.latest_verified_replica_volume,
            &row.latest_verified_replica_at,
        ) {
            lines.push(format!("  Latest verified replica  {volume}  {time}"));
        }
        if row.open_repository_alert && row.needs_first_replica {
            lines.push("  Open access alert for this repository".into());
        }
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
