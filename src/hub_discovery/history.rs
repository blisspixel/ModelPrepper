//! Track sightings within a fixed query window. A gap is never a removal verdict.
pub(crate) mod monitor;

use super::{DiscoveryQuery, DiscoverySnapshot, batch};
use crate::{Error, Result};
use serde::Serialize;
use std::{collections::BTreeMap, path::PathBuf};

// Fit two maximum-size refresh runs (64 scans of 500 candidates each).
const MAX_ROWS: usize = 64_000;

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    run_count: usize,
    partial_scans: usize,
    observed_rows: usize,
    scans: Vec<Scan>,
    timelines: Vec<Timeline>,
    network_contact: bool,
    vault_mutated: bool,
    schedule_mutated: bool,
    license_verified: bool,
    transfer_authorized: bool,
    absence_implies_removal: bool,
    ranked: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Scan {
    file_name: String,
    run: usize,
    retrieved_at_utc: String,
    partial: bool,
    rows: usize,
}

#[derive(Serialize)]
struct Observation {
    run: usize,
    commit: Option<String>,
    gated: bool,
    private: bool,
}

#[derive(Serialize)]
struct Timeline {
    file_name: String,
    repo_id: String,
    first_seen_run: usize,
    last_seen_run: usize,
    missing_runs: usize,
    missing_complete_runs: usize,
    returns: usize,
    commit_changes: usize,
    access_changes: usize,
    observations: Vec<Observation>,
}

fn invalid(message: &'static str) -> Error {
    Error::new("invalid_discovery_snapshot", message)
}

pub(crate) fn build(directories: &[PathBuf]) -> Result<Report> {
    if !(2..=32).contains(&directories.len()) {
        return Err(invalid("supply 2 to 32 scan directories, oldest first"));
    }
    let mut files: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for dir in directories {
        for path in batch::paths(dir)? {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| invalid("expected a named author scan"))?;
            files.entry(name.to_owned()).or_default().push(path);
        }
    }
    let mut report = Report::new(directories.len());
    for (name, paths) in files {
        report.add_series(&name, paths.iter().map(|path| batch::baseline(path)))?;
    }
    Ok(report)
}

pub(super) fn validate_scan(scan: &DiscoverySnapshot) -> Result<()> {
    if !(1..=scan.query.max_pages).contains(&scan.pages_fetched)
        || scan.candidates.len() > (scan.pages_fetched * scan.query.limit) as usize
    {
        return Err(invalid(
            "scan counts exceed the query bounds or lack a fetched page",
        ));
    }
    let author = scan
        .query
        .author
        .as_deref()
        .ok_or_else(|| invalid("expected an author"))?;
    for row in &scan.candidates {
        if !row
            .repo_id
            .split_once('/')
            .is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(author))
        {
            return Err(invalid("repository outside the queried author"));
        }
    }
    Ok(())
}

impl Report {
    pub(super) fn new(run_count: usize) -> Self {
        Self {
            schema_version: 1,
            run_count,
            partial_scans: 0,
            observed_rows: 0,
            scans: Vec::new(),
            timelines: Vec::new(),
            network_contact: false,
            vault_mutated: false,
            schedule_mutated: false,
            license_verified: false,
            transfer_authorized: false,
            absence_implies_removal: false,
            ranked: false,
            workspace_bytes: None,
            guidance: "Gaps do not prove removal. Check access separately and keep prior evidence.",
        }
    }

    pub(super) fn add_series(
        &mut self,
        name: &str,
        scans: impl ExactSizeIterator<Item = Result<DiscoverySnapshot>>,
    ) -> Result<()> {
        if scans.len() != self.run_count {
            return Err(invalid("each run must contain the same named scans"));
        }
        let mut query: Option<DiscoveryQuery> = None;
        let mut sightings: BTreeMap<String, Vec<Observation>> = BTreeMap::new();
        let start = self.scans.len();
        for (index, scan) in scans.enumerate() {
            let scan = scan?;
            if let Some(scope) = &query {
                if scope != &scan.query
                    || self.scans[start + index - 1].retrieved_at_utc >= scan.retrieved_at_utc
                {
                    return Err(invalid(
                        "use identical queries with strictly increasing scan times",
                    ));
                }
            } else {
                query = Some(scan.query.clone());
            }
            validate_scan(&scan)?;
            self.observed_rows += scan.candidates.len();
            if self.observed_rows > MAX_ROWS {
                return Err(invalid(
                    "history exceeds 64000 observations. Split by scan filename across all runs",
                ));
            }
            let run = index + 1;
            let rows = scan.candidates.len();
            for row in scan.candidates {
                sightings.entry(row.repo_id).or_default().push(Observation {
                    run,
                    commit: row.commit,
                    gated: row.gated,
                    private: row.private,
                });
            }
            self.partial_scans += usize::from(scan.partial);
            self.scans.push(Scan {
                file_name: name.to_owned(),
                run,
                retrieved_at_utc: scan.retrieved_at_utc,
                partial: scan.partial,
                rows,
            });
        }
        let scans = &self.scans[start..];
        for (repo_id, observations) in sightings {
            let first_seen_run = observations[0].run;
            let last_seen_run = observations[observations.len() - 1].run;
            let gap = &scans[last_seen_run..];
            let mut returns = 0;
            let mut commit_changes = 0;
            let mut access_changes = 0;
            for pair in observations.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                returns += usize::from(b.run > a.run + 1);
                commit_changes +=
                    usize::from(matches!((&a.commit, &b.commit), (Some(x), Some(y)) if x != y));
                access_changes += usize::from(a.gated != b.gated || a.private != b.private);
            }
            self.timelines.push(Timeline {
                file_name: name.to_owned(),
                repo_id,
                first_seen_run,
                last_seen_run,
                missing_runs: gap.len(),
                missing_complete_runs: gap.iter().filter(|s| !s.partial).count(),
                returns,
                commit_changes,
                access_changes,
                observations,
            });
        }
        Ok(())
    }
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec![format!(
        "Discovery history  {} runs, {} observations, {} partial scans",
        report.run_count, report.observed_rows, report.partial_scans
    )];
    for row in &report.timelines {
        lines.push(format!(
            "{}  {}  last seen in run {}  missed {} ({} complete)  returns {}  commit changes {}  access changes {}",
            row.file_name, row.repo_id, row.last_seen_run, row.missing_runs, row.missing_complete_runs,
            row.returns, row.commit_changes, row.access_changes
        ));
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
