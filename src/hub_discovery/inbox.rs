//! Bind explicit snapshot observations to recorded revisions without resolving any source.
use super::{DiscoveryQuery, DiscoverySort, date, load};
use crate::{
    Config, Error, Result,
    vault::discovery::{self, Record},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

const MAX_INPUTS: usize = 64;
pub(super) const MAX_ROWS: usize = 20_000;

#[derive(Serialize)]
pub(crate) struct Filters {
    pub(crate) pipeline_tags: Vec<String>,
    pub(crate) untagged: bool,
    pub(crate) unrecorded: bool,
    pub(crate) reviewable: bool,
    pub(crate) known_repos: bool,
}

pub(super) fn valid_tag(tag: &str) -> bool {
    (1..=64).contains(&tag.len())
        && tag.as_bytes()[0].is_ascii_alphanumeric()
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Filters {
    fn matches_task(&self, entry: &Entry) -> bool {
        (self.pipeline_tags.is_empty() && !self.untagged)
            || entry
                .observations
                .iter()
                .any(|row| match &row.pipeline_tag {
                    Some(tag) => self.pipeline_tags.contains(tag),
                    None => self.untagged,
                })
    }
}

// Retain evidence from all input rows, even those outside the date and task filters.
#[derive(Default)]
struct RepositoryEvidence {
    commits: BTreeSet<String>,
    unknown_commit: bool,
    access: BTreeSet<(bool, bool)>,
}

#[derive(Default, Serialize)]
struct ReviewableExclusions {
    unknown_commit: usize,
    recorded: usize,
    unknown_sibling: usize,
    multiple_commits: usize,
    conflicting_access: usize,
    restricted_access: usize,
}

impl ReviewableExclusions {
    // Count only the first applicable reason for a task-matched group.
    fn retain(&mut self, entry: &Entry, evidence: &RepositoryEvidence) -> bool {
        let reason = if entry.commit.is_none() {
            &mut self.unknown_commit
        } else if !entry.matches.is_empty() {
            &mut self.recorded
        } else if evidence.unknown_commit {
            &mut self.unknown_sibling
        } else if evidence.commits.len() > 1 {
            &mut self.multiple_commits
        } else if evidence.access.len() > 1 {
            &mut self.conflicting_access
        } else if !evidence.access.contains(&(false, false)) {
            &mut self.restricted_access
        } else {
            return true;
        };
        *reason += 1;
        false
    }
}

#[derive(Serialize)]
pub(crate) struct Inbox {
    schema_version: u32,
    since: Option<String>,
    snapshot_count: usize,
    partial_snapshots: usize,
    sources: Vec<Source>,
    observed_rows: usize,
    filtered_rows: usize,
    filters: Filters,
    excluded_entries: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    reviewable_exclusions: Option<ReviewableExclusions>,
    entries_with_reviews: usize,
    entries_with_custody: usize,
    entries_with_upstream_provenance: usize,
    entries: Vec<Entry>,
    ranked: bool,
    network_contact: bool,
    vault_mutated: bool,
    transfer_authorized: bool,
    license_verified: bool,
    absence_implies_removal: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Source {
    snapshot: usize,
    query: DiscoveryQuery,
    sort: DiscoverySort,
    retrieved_at_utc: String,
    partial: bool,
    observed_rows: usize,
}

#[derive(Serialize)]
struct Observation {
    snapshot: usize,
    pipeline_tag: Option<String>,
    retrieved_at_utc: String,
    sort: DiscoverySort,
    created_at: Option<String>,
    last_modified: Option<String>,
    gated: bool,
    private: bool,
}

type Revisions = BTreeMap<Option<String>, Vec<Observation>>;

fn upstream_record(record: &Record) -> bool {
    matches!(
        record.provenance.as_deref(),
        Some(crate::vault::PROVENANCE_LOCAL_UPSTREAM | crate::vault::PROVENANCE_RANGED_HTTPS)
    )
}

#[derive(Serialize)]
struct Entry {
    repo_id: String,
    commit: Option<String>,
    observations: Vec<Observation>,
    access_flags_disagree: bool,
    multiple_commits: bool,
    matches: Vec<Record>,
    other_revisions: Vec<String>,
}

fn entries(
    observed: BTreeMap<String, Revisions>,
    mut catalog: BTreeMap<String, Vec<Record>>,
) -> Vec<Entry> {
    let mut result = Vec::new();
    for (repo_id, revisions) in observed {
        let multiple_commits = revisions.keys().flatten().count() > 1;
        let mut by_revision: BTreeMap<String, Vec<Record>> = BTreeMap::new();
        for record in catalog.remove(&repo_id).unwrap_or_default() {
            by_revision
                .entry(record.resolved_revision.clone())
                .or_default()
                .push(record);
        }
        let all_revisions: Vec<_> = by_revision.keys().cloned().collect();
        for (commit, observations) in revisions {
            let matches = commit
                .as_ref()
                .and_then(|id| by_revision.remove(id))
                .unwrap_or_default();
            let other_revisions = all_revisions
                .iter()
                .filter(|rev| Some(*rev) != commit.as_ref())
                .cloned()
                .collect();
            let access_flags_disagree = observations
                .windows(2)
                .any(|pair| (pair[0].gated, pair[0].private) != (pair[1].gated, pair[1].private));
            result.push(Entry {
                repo_id: repo_id.clone(),
                commit,
                observations,
                access_flags_disagree,
                multiple_commits,
                matches,
                other_revisions,
            });
        }
    }
    result
}

pub(crate) fn build(
    config: &Config,
    paths: &[PathBuf],
    scan_dir: Option<&std::path::Path>,
    since: Option<String>,
    filters: Filters,
) -> Result<Inbox> {
    if filters.pipeline_tags.len() > 16 || filters.pipeline_tags.iter().any(|t| !valid_tag(t)) {
        return Err(Error::new(
            "invalid_usage",
            "supply up to 16 exact pipeline tags of 1 to 64 ASCII letters, digits, dots, underscores or hyphens, starting with a letter or digit",
        ));
    }
    let directory = scan_dir.map(super::batch::paths).transpose()?;
    let paths = directory.as_deref().unwrap_or(paths);
    if !(1..=MAX_INPUTS).contains(&paths.len()) {
        return Err(Error::new(
            "invalid_discovery_snapshot",
            "inbox requires 1 to 64 snapshots",
        ));
    }
    if let Some(day) = &since {
        date::validate_since(day)?;
    }
    let mut observed = BTreeMap::<String, Revisions>::new();
    let mut evidence = BTreeMap::<String, RepositoryEvidence>::new();
    let mut sources = Vec::new();
    let mut observed_rows = 0;
    let mut filtered_rows = 0;
    for (index, path) in paths.iter().enumerate() {
        let scan = if directory.is_some() {
            super::batch::baseline(path)?
        } else {
            load(path, true)?
        };
        let sort = scan.sort.ok_or_else(|| {
            Error::new(
                "invalid_discovery_snapshot",
                "expected chronological snapshot",
            )
        })?;
        observed_rows += scan.candidates.len();
        if observed_rows > MAX_ROWS {
            return Err(Error::new(
                "invalid_discovery_snapshot",
                "inbox exceeds 20000 input observations",
            ));
        }
        let snapshot = index + 1;
        sources.push(Source {
            snapshot,
            query: scan.query,
            sort,
            retrieved_at_utc: scan.retrieved_at_utc.clone(),
            partial: scan.partial,
            observed_rows: scan.candidates.len(),
        });
        for row in scan.candidates {
            if filters.reviewable {
                let repo = evidence.entry(row.repo_id.clone()).or_default();
                repo.access.insert((row.gated, row.private));
                if let Some(commit) = &row.commit {
                    repo.commits.insert(commit.clone());
                } else {
                    repo.unknown_commit = true;
                }
            }
            if let (Some(day), Some(created), Some(modified)) = (
                since.as_deref(),
                row.created_at.as_deref(),
                row.last_modified.as_deref(),
            ) && created < day
                && modified < day
            {
                filtered_rows += 1;
                continue;
            }
            observed
                .entry(row.repo_id)
                .or_default()
                .entry(row.commit)
                .or_default()
                .push(Observation {
                    snapshot,
                    pipeline_tag: row.pipeline_tag,
                    sort,
                    retrieved_at_utc: scan.retrieved_at_utc.clone(),
                    created_at: row.created_at,
                    last_modified: row.last_modified,
                    gated: row.gated,
                    private: row.private,
                });
        }
    }
    let repos: BTreeSet<_> = observed.keys().cloned().collect();
    let records = discovery::lookup(config, &repos)?;
    // Filter after grouping so a matching observation cannot hide a conflicting one.
    let mut entries = entries(observed, records);
    let before = entries.len();
    let mut reviewable_exclusions = filters.reviewable.then(ReviewableExclusions::default);
    entries.retain(|entry| {
        if filters.known_repos && entry.matches.is_empty() && entry.other_revisions.is_empty() {
            return false;
        }
        if !filters.matches_task(entry) {
            return false;
        }
        if let Some(exclusions) = &mut reviewable_exclusions {
            return exclusions.retain(entry, &evidence[&entry.repo_id]);
        }
        !filters.unrecorded || entry.matches.is_empty()
    });
    Ok(Inbox {
        schema_version: 1,
        filters,
        excluded_entries: before - entries.len(),
        reviewable_exclusions,
        since,
        snapshot_count: sources.len(),
        partial_snapshots: sources.iter().filter(|s| s.partial).count(),
        sources,
        observed_rows,
        filtered_rows,
        entries_with_reviews: entries
            .iter()
            .filter(|e| e.matches.iter().any(|m| m.review.is_some()))
            .count(),
        entries_with_custody: entries
            .iter()
            .filter(|e| e.matches.iter().any(|m| m.provenance.is_some()))
            .count(),
        entries_with_upstream_provenance: entries
            .iter()
            .filter(|e| e.matches.iter().any(upstream_record))
            .count(),
        entries,
        ranked: false,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
        license_verified: false,
        absence_implies_removal: false,
        workspace_bytes: None,
        guidance: "Untrusted observations. Matches are catalog records for a name and commit only. Check the file selection, terms and copy health before any decision. Missing rows do not prove removal.",
    })
}

pub(crate) fn render(report: &Inbox) -> String {
    let mut lines = vec![format!(
        "Discovery inbox  {} entries from {} observations, {} filtered",
        report.entries.len(),
        report.observed_rows,
        report.filtered_rows
    )];
    lines.push(format!(
        "Matching names and revisions  {} with reviews, {} with recorded copies, {} with upstream provenance",
        report.entries_with_reviews, report.entries_with_custody, report.entries_with_upstream_provenance
    ));
    if report.excluded_entries > 0 {
        lines.push(format!(
            "{} grouped entries excluded by filters",
            report.excluded_entries
        ));
    }
    if report.filters.known_repos {
        lines.push("Only repositories with a catalog review or original at any revision.".into());
    }
    if let Some(counts) = &report.reviewable_exclusions {
        lines.push(format!(
            "Reviewable filter  {} unknown commits, {} already recorded, {} with another unknown revision, {} with multiple commits, {} with conflicting access flags, {} restricted",
            counts.unknown_commit, counts.recorded, counts.unknown_sibling, counts.multiple_commits,
            counts.conflicting_access, counts.restricted_access
        ));
        lines.push("All supplied scans checked for conflicts. Review leads only. Confirm access and terms with the publisher.".into());
    }
    if report.partial_snapshots > 0 {
        lines.push(format!(
            "Partial scans  {} of {}. Keep the last complete baseline.",
            report.partial_snapshots, report.snapshot_count
        ));
    }
    for entry in &report.entries {
        let rev = entry.commit.as_deref().unwrap_or("unknown revision");
        lines.push(format!("  {}  {rev}", entry.repo_id));
        let tags: BTreeSet<_> = entry
            .observations
            .iter()
            .map(|row| row.pipeline_tag.as_deref().unwrap_or("(untagged)"))
            .collect();
        lines.push(format!(
            "    Reported tasks  {}",
            tags.into_iter().collect::<Vec<_>>().join(", ")
        ));
        if entry.multiple_commits {
            lines.push("    Multiple commits observed".into());
        }
        if entry.access_flags_disagree {
            lines.push("    Access flags disagree".into());
        } else if entry
            .observations
            .iter()
            .any(|row| row.gated || row.private)
        {
            lines.push("    Restricted access reported".into());
        }
        if entry
            .observations
            .iter()
            .any(|row| row.created_at.is_none() || row.last_modified.is_none())
        {
            lines.push("    Incomplete dates".into());
        }
        if entry.matches.is_empty() {
            lines.push("    No exact catalog match".into());
        }
        for record in &entry.matches {
            lines.push(format!("    Plan {}", record.plan_id));
            if let Some(review) = &record.review {
                lines.push(format!(
                    "      Review {:?}, current policy {}, {} recorded review blockers, {} selected files",
                    review.decision,
                    review.policy_current,
                    review.blocker_count,
                    review.selected_file_count
                ));
                if let Some(profile) = &review.files_profile {
                    lines.push(format!("      Profile {profile}"));
                }
                for path in &review.selection {
                    lines.push(format!("      Selection {path}"));
                }
            }
            if let Some(provenance) = &record.provenance {
                lines.push(format!(
                    "      Recorded copy  {}",
                    crate::present::sanitize_terminal(provenance)
                ));
                if !upstream_record(record) {
                    lines.push(
                        "      Revision label only. Upstream identity is unconfirmed.".into(),
                    );
                }
            }
        }
        if !entry.other_revisions.is_empty() {
            lines.push(format!(
                "    {} other catalog revisions",
                entry.other_revisions.len()
            ));
        }
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{Decision, discovery::ReviewMatch};

    #[test]
    fn only_exact_pins_get_records_and_distinct_selections_survive() {
        let repo = "example/weights".to_string();
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let mut catalog = BTreeMap::new();
        let plan = |id: &str, revision: &str, path: &str| Record {
            plan_id: id.repeat(64),
            resolved_revision: revision.to_owned(),
            provenance: None,
            review: Some(ReviewMatch {
                decision: Decision::Pending,
                policy_current: true,
                blocker_count: 0,
                files_profile: Some("selected-gguf-v1".into()),
                selection: vec![path.into()],
                payload_bytes: 12,
                selected_file_count: 1,
            }),
        };
        catalog.insert(
            repo.clone(),
            vec![
                plan("1", &a, "a.gguf"),
                plan("2", &a, "b.gguf"),
                Record {
                    plan_id: "3".repeat(64),
                    resolved_revision: b.clone(),
                    provenance: Some("local-baseline".into()),
                    review: None,
                },
            ],
        );
        let observed = [None, Some(a.clone()), Some(b.clone())]
            .into_iter()
            .map(|pin| {
                (
                    pin,
                    vec![Observation {
                        pipeline_tag: None,
                        snapshot: 1,
                        retrieved_at_utc: "2026-12-20T12:00:00Z".into(),
                        sort: DiscoverySort::Created,
                        created_at: None,
                        last_modified: None,
                        gated: false,
                        private: false,
                    }],
                )
            })
            .collect();
        let rows = entries(BTreeMap::from([(repo, observed)]), catalog);
        assert_eq!(rows.len(), 3);
        assert!(rows[0].matches.is_empty());
        assert_eq!(rows[0].other_revisions, [a.clone(), b.clone()]);
        assert_eq!(rows[1].matches.len(), 2);
        assert_eq!(
            rows[1].matches[0].review.as_ref().unwrap().selection,
            ["a.gguf"]
        );
        assert_eq!(
            rows[1].matches[1].review.as_ref().unwrap().selection,
            ["b.gguf"]
        );
        assert_eq!(rows[1].other_revisions, [b]);
        assert_eq!(rows[2].other_revisions, [a]);
        assert_eq!(
            rows[2].matches[0].provenance.as_deref(),
            Some("local-baseline")
        );
    }
}
