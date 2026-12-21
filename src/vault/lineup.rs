//! A dated offline model shortlist. No automatic decisions or network access.
use super::{Decision, db, open_catalog, report, restore, review, watch};
use crate::{Config, Error, Result, plan::Blocker, settings::format_size};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    repo: String,
    role: String,
    revision: String,
    file: Option<String>,
    estimate_mb: u64,
    memory_gb: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    largest_file_bytes: Option<u64>,
}

impl Candidate {
    fn args(&self) -> Vec<String> {
        let mut args = vec![
            "propose".into(),
            "--repo".into(),
            self.repo.clone(),
            "--revision".into(),
            self.revision.clone(),
            "--profile".into(),
        ];
        if let Some(file) = &self.file {
            args.extend(["selected-gguf-v1".into(), "--select".into(), file.clone()]);
        } else {
            args.push("publisher-safetensors-v1".into());
        }
        args
    }
}

#[derive(Serialize)]
struct Pick {
    #[serde(flatten)]
    model: Candidate,
    review_args: Vec<String>,
    plan_id: Option<String>,
    blockers: Vec<Blocker>,
    bytes: u64,
    disposition: &'static str,
    included: bool,
    memory_fit: &'static str,
}

#[derive(Serialize)]
pub(crate) struct Lineup {
    schema_version: u32,
    list_date: &'static str,
    target_memory_bytes: Option<u64>,
    remaining_quota_bytes: u64,
    remaining_week_bytes: u64,
    additional_budget_bytes: u64,
    planned_bytes: u64,
    entries: Vec<Pick>,
    network_contact: bool,
    transfer_authorized: bool,
    runtime_tested: bool,
}

impl Lineup {
    pub fn render(&self) -> String {
        let mut lines = vec![format!(
            "Offline lineup  {}  /  {} planned of {} available",
            self.list_date,
            format_size(self.planned_bytes),
            format_size(self.additional_budget_bytes)
        )];
        for p in &self.entries {
            lines.push(format!(
                "{} {}  {}  {}  {}  {} GB target",
                if p.included { "+" } else { " " },
                p.model.role,
                p.model.repo,
                format_size(p.bytes),
                p.disposition.replace('_', " "),
                p.model.memory_gb
            ));
            if !p.blockers.is_empty() {
                lines.push(format!(
                    "  {}",
                    serde_json::to_string(&p.blockers)
                        .unwrap_or_default()
                        .replace('_', " ")
                ));
            }
            if p.included {
                lines.push(format!(
                    "  modelprepper {} --config CONFIG",
                    p.review_args.join(" ")
                ));
            }
        }
        lines.push("Estimates only. Review exact files, rights, staging space and runtime requirements before approval.".into());
        lines.join("\n")
    }
}

fn candidates() -> Result<Vec<Candidate>> {
    serde_json::from_str(include_str!("../../resources/lineup.json"))
        .map_err(|_| Error::new("invalid_lineup", "Cannot read the built-in lineup."))
}

struct Space {
    left: u64,
    free: u64,
}
impl Space {
    fn reserve(&mut self, bytes: u64) -> bool {
        // Budget for a staged copy and its final copy at publication.
        if bytes == 0 || bytes > self.left || bytes > self.free / 2 {
            return false;
        }
        self.left -= bytes;
        self.free -= bytes;
        true
    }
}

pub(crate) fn preview(
    cfg: &Config,
    memory: Option<u64>,
    budget: Option<u64>,
    archive: bool,
    community: bool,
) -> Result<Lineup> {
    let mut config = cfg.clone();
    config.inspect_only = true;
    let catalog = open_catalog(&config, false)?;
    let status = report(&catalog, &config)?;
    if status.state != "ready" {
        return Err(Error::new(
            "vault_not_ready",
            "Check the vault identity before planning.",
        ));
    }
    let label = &config.storage.default_volume;
    let free = status
        .volumes
        .iter()
        .find(|v| v.label == *label && v.state == "mounted" && !v.read_only)
        .and_then(|v| v.available_bytes)
        .ok_or_else(|| {
            Error::new(
                "volume_unavailable",
                "Connect the expected writable destination disk before planning.",
            )
        })?;
    let free = free.saturating_sub(config.storage.min_free_bytes);
    let quota = config
        .storage
        .max_stored_bytes
        .saturating_sub(restore::volume_usage(&catalog, label, None)?);
    let week = watch::week_start(watch::unix_now()? as i64);
    let remaining = config
        .transfer
        .max_transfer_bytes_per_period
        .saturating_sub(watch::ledger_total(&catalog.db, &week)?);
    let available = budget
        .unwrap_or(u64::MAX)
        .min(quota)
        .min(remaining)
        .min(free);
    let target = memory.or_else(|| crate::fit::probe_hardware().total_memory_bytes);
    let mut space = Space {
        left: available,
        free,
    };
    let mut entries = Vec::new();
    for model in candidates()? {
        if model.role == "community" && !community {
            continue;
        }
        let fits = target.map(|n| n >= model.memory_gb.saturating_mul(1_000_000_000));
        let recorded = status.preserved.iter().any(|p| {
            p.repo_id.eq_ignore_ascii_case(&model.repo) && p.resolved_revision == model.revision
        });
        let mut pick = Pick {
            review_args: model.args(),
            plan_id: None,
            blockers: vec![],
            bytes: model.estimate_mb.saturating_mul(1_000_000),
            model,
            disposition: "needs_review",
            included: false,
            memory_fit: match fits {
                Some(true) => "estimated",
                Some(false) => "larger_host",
                None => "unknown",
            },
        };
        if recorded {
            // Custody does not prove which quant is present or that it is runnable.
            pick.disposition = "revision_recorded";
        }
        entries.push(pick);
    }

    // Scan review identities once. Load and authenticate only relevant documents.
    let mut statement = catalog
        .db
        .prepare(
            "SELECT id, json_extract(document,'$.inventory.source.repo_id'),
                json_extract(document,'$.inventory.source.resolved_revision')
         FROM proposals ORDER BY created_at DESC, id",
        )
        .map_err(db)?;
    let mut rows = statement.query([]).map_err(db)?;
    while let Some(row) = rows.next().map_err(db)? {
        let Some(repo) = row.get::<_, Option<String>>(1).map_err(db)? else {
            continue;
        };
        let Some(revision) = row.get::<_, Option<String>>(2).map_err(db)? else {
            continue;
        };
        if !entries.iter().any(|e| {
            e.model.repo.eq_ignore_ascii_case(&repo)
                && e.model.revision == revision
                && !matches!(e.disposition, "revision_recorded" | "declined")
        }) {
            continue;
        }
        let p = review::load(&catalog, &config, &row.get::<_, String>(0).map_err(db)?)?;
        for pick in entries.iter_mut().filter(|e| {
            let profile_matches = match (e.model.file.is_some(), p.review.files_profile.as_deref())
            {
                (true, Some("selected-gguf-v1")) => true,
                (true, _) => false,
                (false, None | Some("publisher-safetensors-v1")) => true,
                (false, Some(_)) => false,
            };
            e.model.repo.eq_ignore_ascii_case(&repo)
                && e.model.revision == revision
                && profile_matches
                && !matches!(e.disposition, "revision_recorded" | "declined")
                && p.review.selection.iter().eq(e.model.file.iter())
        }) {
            if pick.plan_id.is_some() || p.review.volume_label != *label {
                continue;
            }
            if p.decision == Decision::Rejected {
                pick.disposition = "declined";
                pick.plan_id = Some(p.plan_id.clone());
                pick.bytes = p.review.payload_bytes;
                pick.blockers.clear();
                continue;
            }
            if !p.policy_current {
                continue;
            }
            pick.plan_id = Some(p.plan_id.clone());
            pick.bytes = p.review.payload_bytes;
            pick.model.largest_file_bytes =
                p.review.selected_files.iter().map(|f| f.size_bytes).max();
            pick.blockers = p
                .review
                .blockers
                .iter()
                .copied()
                .filter(|b| *b != Blocker::TransferBackendUnqualified)
                .collect();
            pick.disposition = if !pick.blockers.is_empty() {
                "blocked"
            } else if p.decision == Decision::Approved {
                "previously_approved"
            } else {
                "review_saved"
            };
        }
    }
    for pick in &mut entries {
        if matches!(
            pick.disposition,
            "needs_review" | "review_saved" | "blocked"
        ) {
            if pick
                .model
                .largest_file_bytes
                .is_some_and(|n| n > crate::buffers::MAX_SINGLE_GET_BYTES)
            {
                pick.disposition = "above_transfer_file_limit";
            } else if !pick.blockers.is_empty() {
                continue;
            } else if !archive && pick.memory_fit != "estimated" {
                pick.disposition = "outside_memory_target";
            } else if !space.reserve(pick.bytes) {
                pick.disposition = "outside_budget";
            } else {
                pick.included = true;
            }
        }
    }
    Ok(Lineup {
        schema_version: 1,
        list_date: "2026-12-17",
        target_memory_bytes: target,
        remaining_quota_bytes: quota,
        remaining_week_bytes: remaining,
        additional_budget_bytes: available,
        planned_bytes: available - space.left,
        entries,
        network_contact: false,
        transfer_authorized: false,
        runtime_tested: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_peak_and_cumulative_quota_are_distinct() {
        let mut space = Space { left: 10, free: 14 };
        assert!(!space.reserve(8));
        assert!(space.reserve(7));
        assert!(!space.reserve(4));
        assert!(space.reserve(3));
        assert!(!space.reserve(1));
        assert!(!space.reserve(0));
    }

    #[test]
    fn every_shortlist_command_parses_and_pins_one_source() {
        use clap::Parser;
        for c in candidates().unwrap() {
            crate::validation::validate_hex(&c.revision, 40).unwrap();
            assert_eq!(crate::validation::normalize_repo(&c.repo).unwrap(), c.repo);
            if let Some(file) = &c.file {
                crate::validation::validate_file_path(file).unwrap();
            }
            let mut args = vec!["modelprepper".to_owned()];
            args.extend(c.args());
            crate::cli::Cli::try_parse_from(args).unwrap();
        }
    }
}
