//! Read-only dry-run retention and protected-stash policy preview (#140, M8).
//!
//! Classifies preserved custody rows into `stash` (protected) and `regular` pools,
//! evaluates every safety rule (`keep-all` vs `make-room`, `keep-revisions`,
//! `stash-cap`, explicit pins, upstream events, recovery history gaps, non-upstream
//! baselines, newest revision per repository and representation, replicas, stored
//! collections, declared-base dependents, tool links, and unmeasured manifests),
//! and NEVER deletes, moves, or mutates any files or catalog rows.

use super::{db, open_catalog};
use crate::{Config, Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RetentionMode {
    KeepAll,
    MakeRoom,
}

impl RetentionMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim() {
            "keep-all" => Ok(Self::KeepAll),
            "make-room" => Ok(Self::MakeRoom),
            other => Err(Error::new(
                "invalid_retention_mode",
                format!("unsupported retention mode `{other}`; expected `keep-all` or `make-room`"),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeepAll => "keep-all",
            Self::MakeRoom => "make-room",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub mode: RetentionMode,
    pub keep_revisions: usize,
    pub stash_cap_bytes: u64,
}

impl RetentionPolicy {
    /// Default policy reads `[retention]` from config (defaulting to `keep-all`,
    /// keep 2 revisions, and half of `max_stored_bytes` for the protected stash).
    pub fn default_for(config: &Config) -> Self {
        Self {
            mode: RetentionMode::parse(&config.retention.mode).unwrap_or(RetentionMode::KeepAll),
            keep_revisions: config.retention.keep_revisions.max(1),
            stash_cap_bytes: config
                .retention
                .stash_cap_bytes
                .unwrap_or(config.storage.max_stored_bytes / 2),
        }
    }

    pub fn validate(self) -> Result<Self> {
        if self.keep_revisions == 0 {
            return Err(Error::new(
                "invalid_keep_revisions",
                "keep_revisions must be at least 1; the newest sealed revision is never removed",
            ));
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RetentionPolicyView {
    pub mode: RetentionMode,
    pub keep_revisions: usize,
    pub stash_cap_bytes: u64,
    pub quota_bytes: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RetentionEntry {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub volume_label: String,
    pub provenance: String,
    pub pool: &'static str,
    pub revision_rank: usize,
    pub replica_count: usize,
    pub measured_bytes: Option<u64>,
    pub candidate_for_removal: bool,
    pub requires_live_upstream_recheck: bool,
    pub keep_reasons: Vec<&'static str>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RetentionPreviewReport {
    pub schema_version: u32,
    pub dry_run: bool,
    pub vault_mutated: bool,
    pub network_contact: bool,
    pub removal_authorized: bool,
    pub policy: RetentionPolicyView,
    pub stash_count: usize,
    pub regular_count: usize,
    pub candidate_count: usize,
    pub stash_bytes: u64,
    pub regular_bytes: u64,
    pub total_bytes: u64,
    pub reclaimable_bytes: u64,
    pub unmeasured_count: usize,
    pub stash_over_cap: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocated_total_bytes: Option<u64>,
    pub entries: Vec<RetentionEntry>,
    pub guidance: String,
}

struct CustodyRow {
    rowid: i64,
    plan_id: String,
    repo_id: String,
    resolved_revision: String,
    provenance: String,
    volume_label: String,
    measured_bytes: Option<u64>,
    is_gguf: bool,
}

fn inspect_manifest(manifest: &str) -> (Option<u64>, bool) {
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(manifest) else {
        return (None, false);
    };
    let Some(files) = parsed.as_array() else {
        return (None, false);
    };
    if files.is_empty() {
        return (None, false);
    }
    let mut total = 0u64;
    let mut is_gguf = false;
    for entry in files {
        if let Some(path) = entry.get("path").and_then(serde_json::Value::as_str)
            && path.to_ascii_lowercase().ends_with(".gguf")
        {
            is_gguf = true;
        }
        let Some(size) = entry.get("size_bytes").and_then(serde_json::Value::as_u64) else {
            return (None, is_gguf);
        };
        let Some(next) = total.checked_add(size) else {
            return (None, is_gguf);
        };
        total = next;
    }
    (Some(total), is_gguf)
}

fn is_redownloadable_provenance(provenance: &str) -> bool {
    matches!(
        provenance,
        "upstream-verified (ranged https)" | "upstream-verified (local source)"
    )
}

/// Evaluate retention pools and removal candidates offline in strict dry-run mode.
/// Never deletes files, moves directories, contacts a publisher, or mutates the catalog.
pub fn retention_preview(
    config: &Config,
    policy: RetentionPolicy,
) -> Result<RetentionPreviewReport> {
    let policy = policy.validate()?;
    let catalog = open_catalog(config, false)?;
    let conn = &catalog.db;

    let mut stmt = conn
        .prepare(
            "SELECT rowid, plan_id, repo_id, resolved_revision, provenance, volume_label, manifest
             FROM custody
             ORDER BY rowid DESC, plan_id DESC",
        )
        .map_err(db)?;
    let custody_rows: Vec<CustodyRow> = stmt
        .query_map([], |row| {
            let manifest: String = row.get(6)?;
            let (measured_bytes, is_gguf) = inspect_manifest(&manifest);
            Ok(CustodyRow {
                rowid: row.get(0)?,
                plan_id: row.get(1)?,
                repo_id: row.get(2)?,
                resolved_revision: row.get(3)?,
                provenance: row.get(4)?,
                volume_label: row.get(5)?,
                measured_bytes,
                is_gguf,
            })
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;

    let mut protected_ids: BTreeSet<String> = BTreeSet::new();
    {
        let mut s = conn
            .prepare("SELECT plan_id FROM protected_plans")
            .map_err(db)?;
        for id in s.query_map([], |r| r.get::<_, String>(0)).map_err(db)? {
            protected_ids.insert(id.map_err(db)?);
        }
    }

    let mut linked_plan_ids: BTreeSet<String> = BTreeSet::new();
    {
        let mut s = conn
            .prepare("SELECT model_plan_id, tool_plan_id FROM plan_tool_links")
            .map_err(db)?;
        for row in s
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(db)?
        {
            let (model_id, tool_id) = row.map_err(db)?;
            linked_plan_ids.insert(model_id);
            linked_plan_ids.insert(tool_id);
        }
    }

    let mut replica_counts: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut s = conn
            .prepare("SELECT plan_id, COUNT(*) FROM replicas GROUP BY plan_id")
            .map_err(db)?;
        for row in s
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(db)?
        {
            let (plan_id, count) = row.map_err(db)?;
            replica_counts.insert(plan_id, usize::try_from(count).unwrap_or(0));
        }
    }

    let mut open_upstream_repos: BTreeSet<String> = BTreeSet::new();
    let mut closed_upstream_repos: BTreeSet<String> = BTreeSet::new();
    {
        let mut s = conn
            .prepare("SELECT repo_id, cleared_at FROM upstream_events")
            .map_err(db)?;
        for row in s
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
            })
            .map_err(db)?
        {
            let (repo_id, cleared_at) = row.map_err(db)?;
            let repo_key = repo_id.to_ascii_lowercase();
            if cleared_at.is_none() {
                open_upstream_repos.insert(repo_key);
            } else {
                closed_upstream_repos.insert(repo_key);
            }
        }
    }

    let mut gap_repos: BTreeSet<String> = BTreeSet::new();
    if super::upstream::has_gap_table(conn)? {
        let mut s = conn
            .prepare("SELECT repo_id FROM recovery_history_gaps")
            .map_err(db)?;
        for repo in s.query_map([], |r| r.get::<_, String>(0)).map_err(db)? {
            gap_repos.insert(repo.map_err(db)?.to_ascii_lowercase());
        }
    }

    let mut collection_members: BTreeSet<(String, String)> = BTreeSet::new();
    let mut dependent_bases: BTreeSet<(String, Option<String>)> = BTreeSet::new();
    {
        let mut s = conn
            .prepare("SELECT repo_id, revision, base_repo, base_revision FROM collection_entries")
            .map_err(db)?;
        for row in s
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(db)?
        {
            let (repo_id, revision, base_repo, base_revision) = row.map_err(db)?;
            collection_members.insert((repo_id.to_ascii_lowercase(), revision));
            if let Some(base_repo) = base_repo {
                dependent_bases.insert((base_repo.to_ascii_lowercase(), base_revision));
            }
        }
    }

    // Group custody rows by (repo_id ASCII-lowercase, representation bucket) so a GGUF
    // derivative never supersedes a publisher-original safetensors copy of the same
    // repository, and rank by distinct resolved_revision so multiple selections of the
    // same commit share rank.
    let mut by_track: BTreeMap<(String, bool), Vec<&CustodyRow>> = BTreeMap::new();
    for row in &custody_rows {
        by_track
            .entry((row.repo_id.to_ascii_lowercase(), row.is_gguf))
            .or_default()
            .push(row);
    }

    let mut entries = Vec::with_capacity(custody_rows.len());
    let mut stash_count = 0usize;
    let mut regular_count = 0usize;
    let mut candidate_count = 0usize;
    let mut stash_bytes = 0u64;
    let mut regular_bytes = 0u64;
    let mut reclaimable_bytes = 0u64;
    let mut unmeasured_count = 0usize;

    for group in by_track.values_mut() {
        group.sort_by(|a, b| {
            b.rowid
                .cmp(&a.rowid)
                .then_with(|| b.plan_id.cmp(&a.plan_id))
        });
        let mut rev_order: Vec<&str> = Vec::new();
        for row in group.iter().filter(|row| {
            row.measured_bytes.is_some() && is_redownloadable_provenance(&row.provenance)
        }) {
            if !rev_order.contains(&row.resolved_revision.as_str()) {
                rev_order.push(row.resolved_revision.as_str());
            }
        }
        for row in group.iter() {
            if !rev_order.contains(&row.resolved_revision.as_str()) {
                rev_order.push(row.resolved_revision.as_str());
            }
        }

        for row in group.iter() {
            let rank = rev_order
                .iter()
                .position(|&rev| rev == row.resolved_revision)
                .unwrap_or(0);
            let replica_count = replica_counts.get(&row.plan_id).copied().unwrap_or(0);
            let mut keep_reasons: Vec<&'static str> = Vec::new();
            let mut in_stash = false;
            let repo_key = row.repo_id.to_ascii_lowercase();

            if protected_ids.contains(&row.plan_id) {
                keep_reasons.push("explicitly_protected");
                in_stash = true;
            }
            if open_upstream_repos.contains(&repo_key) {
                keep_reasons.push("upstream_unavailable");
                in_stash = true;
            } else if closed_upstream_repos.contains(&repo_key) {
                keep_reasons.push("upstream_was_unavailable");
                in_stash = true;
            }
            if gap_repos.contains(&repo_key) {
                keep_reasons.push("upstream_history_unknown");
                in_stash = true;
            }

            if !is_redownloadable_provenance(&row.provenance) {
                keep_reasons.push("not_upstream_verified");
            }
            if row.measured_bytes.is_none() {
                keep_reasons.push("unmeasured_manifest");
            }
            if rank == 0 {
                keep_reasons.push("newest_revision");
            } else if rank < policy.keep_revisions {
                keep_reasons.push("within_keep_revisions");
            }
            if replica_count > 0 {
                keep_reasons.push("has_recorded_replica");
            }
            if linked_plan_ids.contains(&row.plan_id) {
                keep_reasons.push("linked_to_tools");
            }
            if collection_members.contains(&(repo_key.clone(), row.resolved_revision.clone())) {
                keep_reasons.push("in_stored_collection");
            }
            if dependent_bases.contains(&(repo_key.clone(), Some(row.resolved_revision.clone())))
                || dependent_bases.contains(&(repo_key, None))
            {
                keep_reasons.push("declared_base_dependent");
            }
            if policy.mode == RetentionMode::KeepAll {
                keep_reasons.push("keep_all_mode");
            }

            let pool = if in_stash { "stash" } else { "regular" };
            let candidate_for_removal = !in_stash && keep_reasons.is_empty();

            match row.measured_bytes {
                Some(bytes) => {
                    if in_stash {
                        stash_bytes = stash_bytes.saturating_add(bytes);
                    } else {
                        regular_bytes = regular_bytes.saturating_add(bytes);
                        if candidate_for_removal {
                            reclaimable_bytes = reclaimable_bytes.saturating_add(bytes);
                        }
                    }
                }
                None => unmeasured_count += 1,
            }

            if in_stash {
                stash_count += 1;
            } else {
                regular_count += 1;
            }
            if candidate_for_removal {
                candidate_count += 1;
            }

            entries.push(RetentionEntry {
                plan_id: row.plan_id.clone(),
                repo_id: row.repo_id.clone(),
                resolved_revision: row.resolved_revision.clone(),
                volume_label: row.volume_label.clone(),
                provenance: row.provenance.clone(),
                pool,
                revision_rank: rank,
                replica_count,
                measured_bytes: row.measured_bytes,
                candidate_for_removal,
                requires_live_upstream_recheck: candidate_for_removal,
                keep_reasons,
            });
        }
    }

    let total_bytes = stash_bytes.saturating_add(regular_bytes);
    let stash_over_cap = stash_bytes > policy.stash_cap_bytes;
    let guidance = if stash_over_cap {
        "Protected stash exceeds stash_cap_bytes; stashed copies remain protected. Consider adding a replica volume or expanding disk quota.".into()
    } else if candidate_count > 0 {
        format!(
            "Dry run only: {candidate_count} superseded regular revision(s) would be eligible under make-room after a live upstream re-check. Nothing was removed."
        )
    } else {
        "Dry run only: all preserved revisions are kept under this policy. Nothing was removed."
            .into()
    };

    let allocated_total_bytes = sum_custody_allocated_bytes(conn, config);

    Ok(RetentionPreviewReport {
        schema_version: 1,
        dry_run: true,
        vault_mutated: false,
        network_contact: false,
        removal_authorized: false,
        policy: RetentionPolicyView {
            mode: policy.mode,
            keep_revisions: policy.keep_revisions,
            stash_cap_bytes: policy.stash_cap_bytes,
            quota_bytes: config.storage.max_stored_bytes,
        },
        stash_count,
        regular_count,
        candidate_count,
        stash_bytes,
        regular_bytes,
        total_bytes,
        reclaimable_bytes,
        unmeasured_count,
        stash_over_cap,
        allocated_total_bytes,
        entries,
        guidance,
    })
}

#[cfg(unix)]
fn sum_custody_allocated_bytes(conn: &rusqlite::Connection, config: &Config) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mut stmt = conn
        .prepare("SELECT volume_label, relative_dir, manifest FROM custody")
        .ok()?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .ok()?
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    let mut total = 0u64;
    for (label, rel, manifest) in rows {
        let vol = config.volumes.iter().find(|v| v.label == label)?;
        let entries: Vec<serde_json::Value> = serde_json::from_str(&manifest).ok()?;
        let base = vol.path.join(rel);
        for entry in entries {
            let path = entry.get("path").and_then(serde_json::Value::as_str)?;
            let meta = std::fs::symlink_metadata(crate::verify::local_path(&base, path)).ok()?;
            if !meta.is_file() {
                return None;
            }
            total = total.checked_add(meta.blocks().saturating_mul(512))?;
        }
    }
    Some(total)
}

#[cfg(not(unix))]
fn sum_custody_allocated_bytes(_conn: &rusqlite::Connection, _config: &Config) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{initialize, locate, protect_plan};
    use rusqlite::params;

    fn test_vault() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let vol = root.join("vol");
        std::fs::create_dir_all(&vol).unwrap();
        let cfg_path = root.join("modelprepper.toml");
        let mut cfg = Config::default_for(root.join("catalog"), vol);
        cfg.storage.min_free_bytes = 0;
        cfg.storage.max_stored_bytes = 2_000;
        std::fs::write(&cfg_path, toml::to_string(&cfg).unwrap()).unwrap();
        let located = locate(&cfg, &cfg_path).unwrap();
        initialize(&located).unwrap();
        (dir, located)
    }

    fn insert_custody_file(
        config: &Config,
        plan_id: &str,
        repo_id: &str,
        rev: &str,
        provenance: &str,
        file: &str,
        size: u64,
    ) {
        let catalog = open_catalog(config, false).unwrap();
        let rel = format!("preserved/{repo_id}/{rev}");
        let manifest = format!(r#"[{{"path":"{file}","size_bytes":{size}}}]"#);
        catalog
            .db
            .execute(
                "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest)
                 VALUES (?1, ?2, ?3, ?4, 'primary', ?5, ?6)",
                params![plan_id, repo_id, rev, provenance, rel, manifest],
            )
            .unwrap();
    }

    #[test]
    fn retention_preview_enforces_pools_pins_upstream_events_bases_replicas_and_stash_cap() {
        let (_dir, config) = test_vault();

        // Empty vault preview works cleanly.
        let empty = retention_preview(&config, RetentionPolicy::default_for(&config)).unwrap();
        assert_eq!(empty.entries.len(), 0);
        assert!(empty.guidance.contains("all preserved revisions are kept"));

        let p_old = "a".repeat(64);
        let p_mid = "b".repeat(64);
        let p_new = "c".repeat(64);
        let p_gguf = "9".repeat(64);
        let p_pinned = "d".repeat(64);
        let p_dark = "e".repeat(64);
        let p_cleared = "8".repeat(64);
        let p_gap = "7".repeat(64);
        let p_base = "f".repeat(64);
        let p_local = "1".repeat(64);
        let p_replica = "5".repeat(64);
        let p_member = "6".repeat(64);
        let r1 = "1".repeat(40);
        let r2 = "2".repeat(40);
        let r3 = "3".repeat(40);
        let r_base = "4".repeat(40);

        // Three revisions of example/regular + one GGUF derivative on the same repo.
        insert_custody_file(
            &config,
            &p_old,
            "example/regular",
            &r1,
            "upstream-verified (ranged https)",
            "model.safetensors",
            400,
        );
        insert_custody_file(
            &config,
            &p_mid,
            "example/regular",
            &r2,
            "upstream-verified (ranged https)",
            "model.safetensors",
            400,
        );
        insert_custody_file(
            &config,
            &p_new,
            "example/regular",
            &r3,
            "upstream-verified (ranged https)",
            "model.safetensors",
            400,
        );
        insert_custody_file(
            &config,
            &p_gguf,
            "example/regular",
            &r1,
            "upstream-verified (ranged https)",
            "model-q4.gguf",
            250,
        );

        // Superseded revision that is explicitly pinned -> moves to stash.
        insert_custody_file(
            &config,
            &p_pinned,
            "example/pinned",
            &r1,
            "upstream-verified (ranged https)",
            "model.safetensors",
            700,
        );
        insert_custody_file(
            &config,
            &"2".repeat(64),
            "example/pinned",
            &r2,
            "upstream-verified (ranged https)",
            "model.safetensors",
            100,
        );
        protect_plan(&config, &p_pinned, Some("owner pin")).unwrap();

        // Open upstream event -> stash, pushing stash over cap (700 + 600 > 1000).
        insert_custody_file(
            &config,
            &p_dark,
            "example/dark",
            &r1,
            "upstream-verified (local source)",
            "model.safetensors",
            600,
        );
        // Closed upstream event -> still stash (`upstream_was_unavailable`).
        insert_custody_file(
            &config,
            &p_cleared,
            "example/cleared",
            &r1,
            "upstream-verified (ranged https)",
            "model.safetensors",
            50,
        );
        // Recovery history gap -> stash (`upstream_history_unknown`).
        insert_custody_file(
            &config,
            &p_gap,
            "example/gap",
            &r1,
            "upstream-verified (ranged https)",
            "model.safetensors",
            50,
        );
        {
            let catalog = open_catalog(&config, false).unwrap();
            catalog
                .db
                .execute(
                    "INSERT INTO upstream_events (repo_id, requested_revision, kind, first_seen, last_seen, observations, cleared_at, detail)
                     VALUES ('example/dark', 'main', 'repository_unavailable', 1, 1, 1, NULL, '404'),
                            ('example/cleared', 'main', 'revision_missing', 1, 2, 1, 3, '404')",
                    [],
                )
                .unwrap();
            catalog
                .db
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS recovery_history_gaps (repo_id TEXT PRIMARY KEY CHECK(length(repo_id)>0)) STRICT;
                     INSERT INTO recovery_history_gaps(repo_id) VALUES ('example/gap');",
                )
                .unwrap();
        }

        // Superseded revision with a recorded replica -> kept (`has_recorded_replica`).
        insert_custody_file(
            &config,
            &p_replica,
            "example/replicated",
            &r1,
            "upstream-verified (ranged https)",
            "model.safetensors",
            100,
        );
        insert_custody_file(
            &config,
            &"0".repeat(64),
            "example/replicated",
            &r2,
            "upstream-verified (ranged https)",
            "model.safetensors",
            100,
        );
        {
            let catalog = open_catalog(&config, false).unwrap();
            catalog
                .db
                .execute(
                    "INSERT INTO replicas (plan_id, volume_label, relative_dir, manifest)
                     VALUES (?1, 'backup', 'preserved/example/replicated/r1', '[]')",
                    params![p_replica],
                )
                .unwrap();
        }

        // Superseded revision referenced as declared base AND direct collection member -> kept.
        insert_custody_file(
            &config,
            &p_base,
            "example/base",
            &r_base,
            "upstream-verified (ranged https)",
            "model.safetensors",
            200,
        );
        insert_custody_file(
            &config,
            &"3".repeat(64),
            "example/base",
            &r2,
            "upstream-verified (ranged https)",
            "model.safetensors",
            200,
        );
        insert_custody_file(
            &config,
            &p_member,
            "example/member",
            &r1,
            "upstream-verified (ranged https)",
            "model.safetensors",
            100,
        );
        insert_custody_file(
            &config,
            &"ab".repeat(32),
            "example/member",
            &r2,
            "upstream-verified (ranged https)",
            "model.safetensors",
            100,
        );
        {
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
                    "INSERT INTO collection_entries (name, position, repo_id, revision, note, base_repo, base_revision)
                     VALUES ('kit', 0, 'example/member', ?1, '', 'example/base', ?2)",
                    params![r1, r_base],
                )
                .unwrap();
        }

        // Superseded local-baseline copy -> never eligible for removal.
        insert_custody_file(
            &config,
            &p_local,
            "example/local",
            &r1,
            "local-baseline",
            "model.safetensors",
            100,
        );
        insert_custody_file(
            &config,
            &"4".repeat(64),
            "example/local",
            &r2,
            "upstream-verified (ranged https)",
            "model.safetensors",
            100,
        );

        // Unparseable manifest -> counted as unmeasured and kept (`unmeasured_manifest`).
        {
            let catalog = open_catalog(&config, false).unwrap();
            catalog
                .db
                .execute(
                    "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest)
                     VALUES (?1, 'example/local', ?2, 'upstream-verified (ranged https)', 'primary', 'preserved/x', '{corrupt')",
                    params!["cd".repeat(32), r3],
                )
                .unwrap();
        }

        // 1. Default keep-all mode: zero candidates, stash over cap.
        let keep_all = retention_preview(&config, RetentionPolicy::default_for(&config)).unwrap();
        assert!(keep_all.dry_run);
        assert!(!keep_all.vault_mutated);
        assert!(!keep_all.network_contact);
        assert!(!keep_all.removal_authorized);
        assert_eq!(keep_all.candidate_count, 0);
        assert!(keep_all.stash_over_cap);
        assert_eq!(keep_all.stash_bytes, 1_400);
        assert_eq!(keep_all.unmeasured_count, 1);

        // 2. Make-room mode with keep_revisions=2: only p_old is a candidate.
        let make_room = retention_preview(
            &config,
            RetentionPolicy {
                mode: RetentionMode::MakeRoom,
                keep_revisions: 2,
                stash_cap_bytes: 2_000,
            },
        )
        .unwrap();
        assert_eq!(make_room.candidate_count, 1);
        assert_eq!(make_room.reclaimable_bytes, 400);
        assert!(!make_room.stash_over_cap);

        let find = |id: &str| make_room.entries.iter().find(|e| e.plan_id == id).unwrap();
        assert!(find(&p_old).candidate_for_removal);
        assert!(find(&p_old).requires_live_upstream_recheck);
        // GGUF track on same repo is kept independently as newest GGUF revision.
        assert!(!find(&p_gguf).candidate_for_removal);
        assert!(find(&p_gguf).keep_reasons.contains(&"newest_revision"));
        assert!(
            find(&p_cleared)
                .keep_reasons
                .contains(&"upstream_was_unavailable")
        );
        assert!(
            find(&p_gap)
                .keep_reasons
                .contains(&"upstream_history_unknown")
        );
        assert!(
            find(&p_replica)
                .keep_reasons
                .contains(&"has_recorded_replica")
        );
        assert!(
            find(&p_member)
                .keep_reasons
                .contains(&"in_stored_collection")
        );
        assert!(
            find(&p_base)
                .keep_reasons
                .contains(&"declared_base_dependent")
        );
        assert!(
            find(&p_local)
                .keep_reasons
                .contains(&"not_upstream_verified")
        );
        assert!(
            find(&"cd".repeat(32))
                .keep_reasons
                .contains(&"unmeasured_manifest")
        );

        let rendered = crate::present::render_retention_preview(&make_room);
        assert!(rendered.contains("Retention preview (dry run)"));
        assert!(rendered.contains("make-room"));

        // Invalid mode and keep_revisions == 0 fail closed.
        assert!(RetentionMode::parse("delete-now").is_err());
        assert!(
            retention_preview(
                &config,
                RetentionPolicy {
                    mode: RetentionMode::MakeRoom,
                    keep_revisions: 0,
                    stash_cap_bytes: 0,
                }
            )
            .is_err()
        );
    }

    #[test]
    fn retention_preview_matches_repo_ids_case_insensitively() {
        let (_dir, config) = test_vault();
        let r1 = "1".repeat(40);
        let r2 = "2".repeat(40);
        let p_dark = "11".repeat(32);
        let p_gap = "22".repeat(32);
        let p_member = "33".repeat(32);
        let p_base = "44".repeat(32);
        let p_new = "55".repeat(32);

        for (plan, repo, rev) in [
            (&p_dark, "Qwen/Dark-Model", &r1),
            (&p_gap, "Qwen/Gap-Model", &r1),
            (&p_member, "Qwen/Member-Model", &r1),
            (&p_base, "Qwen/Base-Model", &r1),
            (&p_new, "qwen/base-model", &r2),
        ] {
            insert_custody_file(
                &config,
                plan,
                repo,
                rev,
                "upstream-verified (ranged https)",
                "model.safetensors",
                100,
            );
        }

        let catalog = open_catalog(&config, false).unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO upstream_events (repo_id, requested_revision, kind, first_seen, last_seen, observations, cleared_at, detail)
                 VALUES ('qwen/dark-model', 'main', 'repository_unavailable', 1, 1, 1, NULL, '404')",
                [],
            )
            .unwrap();
        catalog
            .db
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS recovery_history_gaps (repo_id TEXT PRIMARY KEY CHECK(length(repo_id)>0)) STRICT;
                 INSERT INTO recovery_history_gaps(repo_id) VALUES ('QWEN/GAP-MODEL');",
            )
            .unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO collections (name, replica) VALUES ('c', NULL)",
                [],
            )
            .unwrap();
        catalog
            .db
            .execute(
                "INSERT INTO collection_entries (name, position, repo_id, revision, note, base_repo, base_revision)
                 VALUES ('c', 0, 'qwen/member-model', ?1, '', 'QWEN/BASE-MODEL', ?1)",
                params![r1],
            )
            .unwrap();
        drop(catalog);

        let report = retention_preview(
            &config,
            RetentionPolicy {
                mode: RetentionMode::MakeRoom,
                keep_revisions: 1,
                stash_cap_bytes: 1_000,
            },
        )
        .unwrap();
        let entry = |id: &str| report.entries.iter().find(|e| e.plan_id == id).unwrap();
        assert_eq!(entry(&p_dark).pool, "stash");
        assert!(
            entry(&p_dark)
                .keep_reasons
                .contains(&"upstream_unavailable")
        );
        assert_eq!(entry(&p_gap).pool, "stash");
        assert!(
            entry(&p_gap)
                .keep_reasons
                .contains(&"upstream_history_unknown")
        );
        assert!(!entry(&p_member).candidate_for_removal);
        assert!(
            entry(&p_member)
                .keep_reasons
                .contains(&"in_stored_collection")
        );
        assert!(!entry(&p_base).candidate_for_removal);
        assert!(
            entry(&p_base)
                .keep_reasons
                .contains(&"declared_base_dependent")
        );

        // Empty manifest is treated as unmeasured, and local-baseline cannot displace newest upstream revision.
        assert_eq!(inspect_manifest("[]"), (None, false));
        let rev_new = "f".repeat(40);
        let p_upstream_old = "8".repeat(64);
        let p_baseline_new = "9".repeat(64);
        let catalog = open_catalog(&config, false).unwrap();
        let m_ok = serde_json::json!([{"path": "weights.safetensors", "sha256": "1".repeat(64), "size_bytes": 100}]).to_string();
        for (id, prov, rev) in [
            (&p_upstream_old, "upstream-verified (ranged https)", &r1),
            (&p_baseline_new, "local-baseline", &rev_new),
        ] {
            catalog
                .db
                .execute(
                    "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest)
                     VALUES (?1, 'example/mixed-track', ?2, ?3, 'primary', ?4, ?5)",
                    params![id, rev, prov, format!("preserved/example/mixed-track/{rev}"), m_ok],
                )
                .unwrap();
        }
        drop(catalog);
        let mixed_report = retention_preview(
            &config,
            RetentionPolicy {
                mode: RetentionMode::MakeRoom,
                keep_revisions: 1,
                stash_cap_bytes: 1_000,
            },
        )
        .unwrap();
        let old_up = mixed_report
            .entries
            .iter()
            .find(|e| e.plan_id == p_upstream_old)
            .unwrap();
        assert!(old_up.keep_reasons.contains(&"newest_revision"));
        assert!(!old_up.candidate_for_removal);
    }
}
