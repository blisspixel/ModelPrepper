//! Read-only offline capability-cluster report across custody, replicas, tool
//! links, protection pins, verification history, upstream events, and declared
//! base repositories in saved collections.
use super::{db, open_catalog};
use crate::{Config, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ClusterEntry {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub volume_label: String,
    pub protected: bool,
    pub replica_count: usize,
    pub tool_link_count: usize,
    pub verification_status: &'static str,
    pub open_alerts: usize,
    pub declared_bases: Vec<String>,
    pub missing_bases: Vec<String>,
    pub stack_complete: bool,
    pub gaps: Vec<&'static str>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ClusterReport {
    pub schema_version: u32,
    pub total_originals: usize,
    pub complete_stacks: usize,
    pub entries_with_gaps: usize,
    pub entries: Vec<ClusterEntry>,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

fn table_exists(conn: &rusqlite::Connection, name: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
    .map_err(db)
}

/// Summarize how complete each preserved model's offline stack is without
/// touching model files, mutating the catalog, or contacting any network host.
pub fn cluster(config: &Config) -> Result<ClusterReport> {
    let catalog = open_catalog(config, false)?;
    let mut stmt = catalog
        .db
        .prepare(
            "SELECT plan_id, repo_id, resolved_revision, provenance, volume_label
             FROM custody ORDER BY repo_id, resolved_revision, plan_id",
        )
        .map_err(db)?;
    let rows: Vec<(String, String, String, String, String)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    drop(stmt);

    let mut custody_by_repo: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
    for (plan_id, repo, rev, _, _) in &rows {
        custody_by_repo
            .entry(repo.to_ascii_lowercase())
            .or_default()
            .push((plan_id.as_str(), rev.as_str()));
    }

    let mut replica_counts: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut s = catalog
            .db
            .prepare("SELECT plan_id, COUNT(*) FROM replicas GROUP BY plan_id")
            .map_err(db)?;
        let iter = s
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(db)?;
        for item in iter {
            let (plan, count) = item.map_err(db)?;
            replica_counts.insert(plan, count.max(0) as usize);
        }
    }

    let mut tool_counts: BTreeMap<String, usize> = BTreeMap::new();
    if table_exists(&catalog.db, "plan_tool_links")? {
        let mut s = catalog
            .db
            .prepare("SELECT model_plan_id, COUNT(*) FROM plan_tool_links GROUP BY model_plan_id")
            .map_err(db)?;
        let iter = s
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(db)?;
        for item in iter {
            let (plan, count) = item.map_err(db)?;
            tool_counts.insert(plan, count.max(0) as usize);
        }
    }

    let mut protected_set: BTreeSet<String> = BTreeSet::new();
    if table_exists(&catalog.db, "protected_plans")? {
        let mut s = catalog
            .db
            .prepare("SELECT plan_id FROM protected_plans")
            .map_err(db)?;
        let iter = s.query_map([], |r| r.get::<_, String>(0)).map_err(db)?;
        for item in iter {
            protected_set.insert(item.map_err(db)?);
        }
    }

    let mut verifications: BTreeMap<(String, String), String> = BTreeMap::new();
    if table_exists(&catalog.db, "verification_history")? {
        let mut s = catalog
            .db
            .prepare(
                "SELECT plan_id, volume_label, status FROM verification_history WHERE copy_kind = 'custody'",
            )
            .map_err(db)?;
        let iter = s
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(db)?;
        for item in iter {
            let (plan, vol, status) = item.map_err(db)?;
            verifications.insert((plan, vol), status);
        }
    }

    let mut alert_counts: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut s = catalog
            .db
            .prepare(
                "SELECT repo_id, COUNT(*) FROM upstream_events WHERE cleared_at IS NULL GROUP BY repo_id",
            )
            .map_err(db)?;
        let iter = s
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(db)?;
        for item in iter {
            let (repo, count) = item.map_err(db)?;
            alert_counts.insert(repo.to_ascii_lowercase(), count.max(0) as usize);
        }
    }

    let mut bases_by_repo: BTreeMap<String, BTreeSet<(String, Option<String>)>> = BTreeMap::new();
    if table_exists(&catalog.db, "collection_entries")? {
        let mut s = catalog
            .db
            .prepare(
                "SELECT repo_id, base_repo, base_revision FROM collection_entries WHERE base_repo IS NOT NULL",
            )
            .map_err(db)?;
        let iter = s
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(db)?;
        for item in iter {
            let (repo, base, base_rev) = item.map_err(db)?;
            bases_by_repo
                .entry(repo.to_ascii_lowercase())
                .or_default()
                .insert((base, base_rev));
        }
    }

    let mut entries = Vec::with_capacity(rows.len());
    let mut complete_stacks = 0usize;
    let mut entries_with_gaps = 0usize;
    for (plan_id, repo_id, resolved_revision, provenance, volume_label) in &rows {
        let lower = repo_id.to_ascii_lowercase();
        let is_tool_kit = lower.starts_with("local-tools/");
        let replica_count = replica_counts.get(plan_id).copied().unwrap_or(0);
        let tool_link_count = tool_counts.get(plan_id).copied().unwrap_or(0);
        let protected = protected_set.contains(plan_id);
        let open_alerts = alert_counts.get(&lower).copied().unwrap_or(0);
        let verification_status = match verifications
            .get(&(plan_id.clone(), volume_label.clone()))
            .map(String::as_str)
        {
            Some("verified") => "verified",
            Some("damaged") => "damaged",
            _ => "unverified",
        };
        let declared_reqs: Vec<&(String, Option<String>)> = bases_by_repo
            .get(&lower)
            .map(|s| s.iter().collect())
            .unwrap_or_default();
        let declared_bases: Vec<String> = declared_reqs.iter().map(|(b, _)| b.clone()).collect();
        let missing_bases: Vec<String> = declared_reqs
            .iter()
            .filter(|(base, base_rev)| {
                let Some(candidates) = custody_by_repo.get(&base.to_ascii_lowercase()) else {
                    return true;
                };
                !candidates.iter().any(|(cand_plan, cand_rev)| {
                    let rev_ok = base_rev.as_deref().is_none_or(|req| *cand_rev == req);
                    let healthy = rows
                        .iter()
                        .find(|(p, _, _, _, _)| p == cand_plan)
                        .is_none_or(|(p, _, _, _, v)| {
                            verifications
                                .get(&(p.clone(), v.clone()))
                                .map(String::as_str)
                                != Some("damaged")
                        });
                    rev_ok && healthy
                })
            })
            .map(|(b, _)| b.clone())
            .collect();
        let mut gaps = Vec::new();
        if replica_count == 0 {
            gaps.push("missing_backup");
        }
        if !is_tool_kit && tool_link_count == 0 {
            gaps.push("missing_tool_link");
        }
        if verification_status == "damaged" {
            gaps.push("damaged_copy");
        } else if verification_status != "verified" {
            gaps.push("unverified_copy");
        }
        if !missing_bases.is_empty() {
            gaps.push("missing_declared_base");
        }
        let stack_complete = gaps.is_empty();
        if stack_complete {
            complete_stacks += 1;
        } else {
            entries_with_gaps += 1;
        }
        let plan_id = plan_id.clone();
        let repo_id = repo_id.clone();
        let resolved_revision = resolved_revision.clone();
        let provenance = provenance.clone();
        let volume_label = volume_label.clone();
        entries.push(ClusterEntry {
            plan_id,
            repo_id,
            resolved_revision,
            provenance,
            volume_label,
            protected,
            replica_count,
            tool_link_count,
            verification_status,
            open_alerts,
            declared_bases,
            missing_bases,
            stack_complete,
            gaps,
        });
    }

    Ok(ClusterReport {
        schema_version: 1,
        total_originals: entries.len(),
        complete_stacks,
        entries_with_gaps,
        entries,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cluster_reports_empty_gaps_missing_bases_and_complete_stack() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let primary = root.join("primary");
        let backup = root.join("backup");
        fs::create_dir_all(&backup).unwrap();
        let mut config = Config::default_for(root.join("catalog"), primary);
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();

        let empty = cluster(&config).unwrap();
        assert_eq!(empty.total_originals, 0);
        assert_eq!(empty.complete_stacks, 0);
        assert!(!empty.vault_mutated);

        // Import one model with no replica, tool link, or verification yet.
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("weights.bin"), b"payload").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/quant",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        // Add a collection declaring a missing base repo.
        let catalog = open_catalog(&config, false).unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO collections (name, replica) VALUES ('kit', NULL)",
                [],
            )
            .unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO collection_entries (name, position, repo_id, revision, note, base_repo)
                 VALUES ('kit', 0, 'example/quant', 'main', 'quant', 'example/base')",
                [],
            )
            .unwrap();
        drop(catalog);

        let with_gaps = cluster(&config).unwrap();
        assert_eq!(with_gaps.total_originals, 1);
        assert_eq!(with_gaps.complete_stacks, 0);
        assert_eq!(with_gaps.entries_with_gaps, 1);
        assert!(with_gaps.entries[0].gaps.contains(&"missing_backup"));
        assert!(with_gaps.entries[0].gaps.contains(&"missing_tool_link"));
        assert!(with_gaps.entries[0].gaps.contains(&"unverified_copy"));
        assert!(with_gaps.entries[0].gaps.contains(&"missing_declared_base"));
        let gap_text = crate::present::render_cluster(&with_gaps, 80);
        assert!(gap_text.contains("example/quant"));
        assert!(gap_text.contains("missing_backup"));

        // Close every gap: add backup replica, link tool set, import declared base, record verified.
        let base_src = root.join("base-src");
        fs::create_dir_all(&base_src).unwrap();
        fs::write(base_src.join("base.bin"), b"base-payload").unwrap();
        let base_imp = crate::vault::import_baseline(
            &config,
            &base_src,
            "example/base",
            "fedcba9876543210fedcba9876543210fedcba98",
            "primary",
        )
        .unwrap();
        let _ = backup;
        let catalog = open_catalog(&config, false).unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO replicas (plan_id, volume_label, relative_dir, manifest)
                 VALUES (?1, 'backup', 'preserved/r', '[]')",
                [&imported.plan_id],
            )
            .unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO plan_tool_links (model_plan_id, tool_plan_id, note, linked_at)
                 VALUES (?1, ?2, '', 1)",
                rusqlite::params![&imported.plan_id, &base_imp.plan_id],
            )
            .unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO verification_history (copy_kind, plan_id, volume_label, last_verified_at, status, detail)
                 VALUES ('custody', ?1, 'primary', 100, 'verified', 'ok')",
                [&imported.plan_id],
            )
            .unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO verification_history (copy_kind, plan_id, volume_label, last_verified_at, status, detail)
                 VALUES ('custody', ?1, 'primary', 100, 'damaged', 'bitrot')",
                [&base_imp.plan_id],
            )
            .unwrap();
        drop(catalog);

        let after = cluster(&config).unwrap();
        assert_eq!(after.total_originals, 2);
        assert_eq!(after.complete_stacks, 0);
        assert_eq!(after.entries_with_gaps, 2);
        let quant = after
            .entries
            .iter()
            .find(|e| e.repo_id == "example/quant")
            .unwrap();
        // Base copy is marked damaged, so missing_declared_base stays flagged.
        assert!(!quant.stack_complete);
        assert!(quant.gaps.contains(&"missing_declared_base"));
        let base_entry = after
            .entries
            .iter()
            .find(|e| e.repo_id == "example/base")
            .unwrap();
        assert!(base_entry.gaps.contains(&"damaged_copy"));

        // Marking base healthy closes the declared-base gap; local-tools/* kits omit missing_tool_link.
        let tool_src = root.join("tool-src");
        fs::create_dir_all(&tool_src).unwrap();
        fs::write(tool_src.join("tool.bin"), b"tool").unwrap();
        crate::vault::import_baseline(
            &config,
            &tool_src,
            "local-tools/sample-kit",
            "1111111111111111111111111111111111111111",
            "primary",
        )
        .unwrap();
        let catalog = open_catalog(&config, false).unwrap();
        catalog
            .db
            .execute(
                "UPDATE verification_history SET status = 'verified' WHERE plan_id = ?1",
                [&base_imp.plan_id],
            )
            .unwrap();
        drop(catalog);
        let healed = cluster(&config).unwrap();
        let quant = healed
            .entries
            .iter()
            .find(|e| e.repo_id == "example/quant")
            .unwrap();
        assert!(quant.stack_complete);
        assert!(quant.gaps.is_empty());
        let tool_entry = healed
            .entries
            .iter()
            .find(|e| e.repo_id == "local-tools/sample-kit")
            .unwrap();
        assert!(!tool_entry.gaps.contains(&"missing_tool_link"));
        let complete_text = crate::present::render_cluster(&healed, 80);
        assert!(complete_text.contains("complete"));
        let empty_text = crate::present::render_cluster(&empty, 80);
        assert!(empty_text.contains("empty"));
        let all_ok = ClusterReport {
            schema_version: 1,
            total_originals: 1,
            complete_stacks: 1,
            entries_with_gaps: 0,
            entries: vec![],
            network_contact: false,
            vault_mutated: false,
            transfer_authorized: false,
        };
        assert!(crate::present::render_cluster(&all_ok, 80).contains("complete"));
    }
}
