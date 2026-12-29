//! One event per repository for the most recent transition, across both sort windows.
use crate::{Config, Result, vault::discovery};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    run_count: usize,
    partial_scans: usize,
    pub(crate) latest_partial_scans: usize,
    latest_partial_files: Vec<String>,
    pub(crate) latest_empty_files: Vec<String>,
    pub(crate) event_count: usize,
    reason_counts: BTreeMap<&'static str, usize>,
    gaps_with_partial_coverage: usize,
    pub(crate) restriction_count: usize,
    pub(crate) recorded_event_count: Option<usize>,
    events: Vec<Event>,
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
struct Event {
    repo_id: String,
    latest_author_partial: bool,
    reasons: Vec<&'static str>,
    restrictions_added: Vec<&'static str>,
    restrictions_lifted: Vec<&'static str>,
    catalog: Option<CatalogEvidence>,
    previous_seen_run: Option<usize>,
    previous: Vec<Sighting>,
    current: Vec<Sighting>,
}

#[derive(Serialize)]
struct CatalogEvidence {
    review_count: usize,
    original_count: usize,
    previous_pin_recorded: Option<bool>,
    current_pin_recorded: Option<bool>,
}

impl Report {
    pub(crate) fn match_catalog(&mut self, config: &Config) -> Result<()> {
        let ids = self
            .events
            .iter()
            .map(|event| event.repo_id.clone())
            .collect();
        let records = discovery::lookup(config, &ids)?;
        let mut recorded = 0;
        for event in &mut self.events {
            let rows = records.get(&event.repo_id).map_or(&[][..], Vec::as_slice);
            let pin_recorded = |window: &[Sighting]| {
                access(window)?;
                commit(window).map(|pin| rows.iter().any(|r| r.resolved_revision == pin))
            };
            recorded += usize::from(!rows.is_empty());
            event.catalog = Some(CatalogEvidence {
                review_count: rows.iter().filter(|r| r.review.is_some()).count(),
                original_count: rows.iter().filter(|r| r.provenance.is_some()).count(),
                previous_pin_recorded: pin_recorded(&event.previous),
                current_pin_recorded: pin_recorded(&event.current),
            });
        }
        self.recorded_event_count = Some(recorded);
        Ok(())
    }
}

#[derive(Serialize)]
struct Sighting {
    file_name: String,
    commit: Option<String>,
    gated: bool,
    private: bool,
}

impl Sighting {
    fn access(&self) -> (bool, bool) {
        (self.gated, self.private)
    }
}

// A missing value prevents comparison but is not itself a disagreement.
fn consensus<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|item| item == first).then_some(first)
}

fn commit(rows: &[Sighting]) -> Option<&str> {
    consensus(rows.iter().map(|row| row.commit.as_deref())).flatten()
}

fn access(rows: &[Sighting]) -> Option<(bool, bool)> {
    consensus(rows.iter().map(Sighting::access))
}

impl Event {
    fn classify(&mut self, run: usize) {
        let consecutive = self.previous_seen_run == Some(run - 1);
        if self.current.is_empty() {
            if consecutive {
                self.reasons.push("gap");
            }
            return;
        }
        if self.previous_seen_run.is_none() {
            self.reasons.push("first_seen");
        } else if !consecutive {
            self.reasons.push("returned");
        } else {
            if let (Some(a), Some(b)) = (commit(&self.previous), commit(&self.current))
                && a != b
            {
                self.reasons.push("commit_changed");
            }
            if let (Some(a), Some(b)) = (access(&self.previous), access(&self.current))
                && a != b
            {
                self.reasons.push("access_changed");
                for (name, before, after) in [("gated", a.0, b.0), ("private", a.1, b.1)] {
                    match (before, after) {
                        (false, true) => self.restrictions_added.push(name),
                        (true, false) => self.restrictions_lifted.push(name),
                        _ => {}
                    }
                }
            }
        }
        let mut known = self.current.iter().filter_map(|row| row.commit.as_deref());
        if access(&self.current).is_none()
            || known
                .next()
                .is_some_and(|first| known.any(|other| other != first))
        {
            self.reasons.push("conflicting_observations");
        }
    }
}

pub(crate) fn build(directories: &[PathBuf]) -> Result<Report> {
    from_history(super::build(directories)?)
}

pub(in crate::hub_discovery) fn from_history(history: super::Report) -> Result<Report> {
    let run_count = history.run_count;
    // History orders each filename separately. Combining windows also requires
    // every scan for an author to precede that author's next run.
    let mut latest = BTreeMap::new();
    for scan in &history.scans {
        let (author, _) = scan
            .file_name
            .rsplit_once('-')
            .ok_or_else(|| super::invalid("expected a named author scan"))?;
        let timestamp = scan.retrieved_at_utc.as_str();
        let end = latest.entry((author, scan.run)).or_insert(timestamp);
        *end = (*end).max(timestamp);
    }
    for scan in &history.scans {
        if let Some((author, _)) = scan.file_name.rsplit_once('-')
            && let Some(end) = latest.get(&(author, scan.run - 1))
            && *end >= scan.retrieved_at_utc.as_str()
        {
            return Err(super::invalid(
                "separate each author's runs in time before combining windows",
            ));
        }
    }
    let latest_empty_files = history
        .scans
        .iter()
        .filter(|scan| scan.run == run_count && scan.rows == 0)
        .map(|scan| scan.file_name.clone())
        .collect();
    let latest_partial_files: Vec<_> = history
        .scans
        .into_iter()
        .filter(|scan| scan.run == run_count && scan.partial)
        .map(|scan| scan.file_name)
        .collect();
    let partial_authors: BTreeSet<_> = latest_partial_files
        .iter()
        .filter_map(|file| file.rsplit_once('-').map(|(author, _)| author))
        .collect();
    let mut repos = BTreeMap::new();
    for timeline in history.timelines {
        let event = repos
            .entry(timeline.repo_id.clone())
            .or_insert_with(|| Event {
                latest_author_partial: timeline
                    .file_name
                    .rsplit_once('-')
                    .is_some_and(|(author, _)| partial_authors.contains(author)),
                repo_id: timeline.repo_id,
                reasons: vec![],
                restrictions_added: vec![],
                restrictions_lifted: vec![],
                catalog: None,
                previous_seen_run: None,
                previous: vec![],
                current: vec![],
            });
        // Keep just the last earlier sighting per window and the latest one.
        for row in timeline.observations.into_iter().rev().take(2) {
            let target = if row.run == run_count {
                &mut event.current
            } else {
                if event.previous_seen_run > Some(row.run) {
                    break;
                }
                if event.previous_seen_run != Some(row.run) {
                    event.previous_seen_run = Some(row.run);
                    event.previous.clear();
                }
                &mut event.previous
            };
            target.push(Sighting {
                file_name: timeline.file_name.clone(),
                commit: row.commit,
                gated: row.gated,
                private: row.private,
            });
        }
    }
    let events: Vec<_> = repos
        .into_values()
        .filter_map(|mut event| {
            event.classify(run_count);
            (!event.reasons.is_empty()).then_some(event)
        })
        .collect();
    let mut reason_counts = BTreeMap::new();
    for reason in events.iter().flat_map(|event| &event.reasons) {
        *reason_counts.entry(*reason).or_default() += 1;
    }
    Ok(Report {
        schema_version: 1,
        run_count,
        partial_scans: history.partial_scans,
        latest_partial_scans: latest_partial_files.len(),
        latest_partial_files,
        latest_empty_files,
        event_count: events.len(),
        reason_counts,
        gaps_with_partial_coverage: events
            .iter()
            .filter(|event| event.latest_author_partial && event.current.is_empty())
            .count(),
        restriction_count: events
            .iter()
            .filter(|e| !e.restrictions_added.is_empty())
            .count(),
        recorded_event_count: None,
        events,
        network_contact: false,
        vault_mutated: false,
        schedule_mutated: false,
        license_verified: false,
        transfer_authorized: false,
        absence_implies_removal: false,
        ranked: false,
        workspace_bytes: None,
        guidance: "Gaps do not establish removal. Check access independently. Inspect conflicting observations before using a pin.",
    })
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec![format!(
        "Discovery monitor  run {}  {} events  {} partial scans in latest run",
        report.run_count, report.event_count, report.latest_partial_scans
    )];
    lines.push(format!(
        "New restrictions on {} repositories",
        report.restriction_count
    ));
    for (reason, count) in &report.reason_counts {
        lines.push(format!("  {reason}  {count}"));
    }
    if report.gaps_with_partial_coverage > 0 {
        lines.push(format!(
            "Gaps with partial author coverage  {}",
            report.gaps_with_partial_coverage
        ));
    }
    if let Some(n) = report.recorded_event_count {
        lines.push(format!("Changes on {n} recorded repositories"));
    }
    for file in &report.latest_empty_files {
        lines.push(format!(
            "  Empty scan  {file}  Check publisher spelling and capitalization."
        ));
    }
    for file in &report.latest_partial_files {
        lines.push(format!("  partial  {file}"));
    }
    for event in &report.events {
        lines.push(format!("{}  {}", event.repo_id, event.reasons.join(", ")));
        if event.latest_author_partial {
            lines.push("  Latest author coverage is partial.".into());
        }
        for (label, flags) in [
            ("added", &event.restrictions_added),
            ("lifted", &event.restrictions_lifted),
        ] {
            if !flags.is_empty() {
                lines.push(format!("  {label}  {}", flags.join(", ")));
            }
        }
        if let Some(c) = &event.catalog {
            let pin = |value| match value {
                Some(true) => "recorded",
                Some(false) => "unrecorded",
                None => "unknown",
            };
            lines.push(format!(
                "  catalog  {} reviews  {} originals  prior pin {}  latest pin {}",
                c.review_count,
                c.original_count,
                pin(c.previous_pin_recorded),
                pin(c.current_pin_recorded)
            ));
        }
        for (label, rows) in [("prior", &event.previous), ("latest", &event.current)] {
            for row in rows {
                lines.push(format!(
                    "  {label}  {}  {}  gated {}  private {}",
                    row.file_name,
                    row.commit.as_deref().unwrap_or("unknown commit"),
                    row.gated,
                    row.private
                ));
            }
        }
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
