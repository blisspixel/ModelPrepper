//! Freeze author queries before opening a connection. No saved URL is a target.
use super::{
    DiscoverySnapshot, DiscoverySort, batch, compare_snapshots, history, save_json, save_snapshot,
    scan_with_policy,
};
use crate::{Error, Result, http::Http};
use serde::Serialize;
use std::{fs, path::Path};
use url::Url;

pub(crate) struct Plan {
    report: Report,
    previous: Vec<DiscoverySnapshot>,
}

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    pub(crate) ok: bool,
    mode: &'static str,
    publisher_host: &'static str,
    scan_count: usize,
    max_pages_total: u32,
    scans: Vec<Scan>,
    pub(crate) partial_scans: usize,
    pub(crate) empty_files: Vec<String>,
    monitor_enabled: bool,
    pub(crate) monitor_event_count: Option<usize>,
    pub(crate) monitor_restriction_count: Option<usize>,
    observed_rows: usize,
    inbox_row_limit: usize,
    network_contact: bool,
    output_created: bool,
    transfer_authorized: bool,
    license_verified: bool,
    vault_mutated: bool,
    schedule_mutated: bool,
    absence_implies_removal: bool,
    ranked: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Scan {
    file_name: String,
    author: String,
    sort: DiscoverySort,
    limit: u32,
    max_pages: u32,
    previous_at_utc: String,
    previous_partial: bool,
    previous_rows: usize,
    status: &'static str,
    error_code: Option<&'static str>,
    retry_after_seconds: Option<u64>,
    result: Option<Observation>,
}

#[derive(Serialize)]
struct Observation {
    current_at_utc: String,
    pages_fetched: u32,
    rows: usize,
    changes: usize,
    unchanged: usize,
    not_observed: usize,
}

pub(crate) fn prepare(directory: &Path, output: Option<&Path>) -> Result<Plan> {
    let files = batch::paths(directory)?;
    let mut previous = Vec::new();
    let mut scans = Vec::new();
    for file in files {
        let mut old = batch::baseline(&file)?;
        // Retain only the comparison fields from each row, never a request target.
        for row in &mut old.candidates {
            row.tags = Vec::new();
            row.pipeline_tag = None;
        }
        let invalid = || {
            Error::new(
                "invalid_discovery_snapshot",
                "expected a named chronological author scan",
            )
        };
        scans.push(Scan {
            file_name: file
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(invalid)?
                .into(),
            author: old.query.author.clone().ok_or_else(invalid)?,
            sort: old.sort.ok_or_else(invalid)?,
            limit: old.query.limit,
            max_pages: old.query.max_pages,
            previous_at_utc: old.retrieved_at_utc.clone(),
            previous_partial: old.partial,
            previous_rows: old.candidates.len(),
            status: "planned",
            error_code: None,
            retry_after_seconds: None,
            result: None,
        });
        previous.push(old);
    }
    if let Some(path) = output {
        batch::validate_output(path)?;
    }
    Ok(Plan {
        previous,
        report: Report {
            schema_version: 1,
            ok: true,
            mode: "preview",
            publisher_host: "huggingface.co",
            scan_count: scans.len(),
            max_pages_total: scans.iter().map(|s| s.max_pages).sum(),
            empty_files: scans
                .iter()
                .filter(|s| s.previous_rows == 0)
                .map(|s| s.file_name.clone())
                .collect(),
            scans,
            partial_scans: 0,
            monitor_enabled: false,
            monitor_event_count: None,
            monitor_restriction_count: None,
            observed_rows: 0,
            inbox_row_limit: super::inbox::MAX_ROWS,
            network_contact: false,
            output_created: false,
            transfer_authorized: false,
            license_verified: false,
            vault_mutated: false,
            schedule_mutated: false,
            absence_implies_removal: false,
            ranked: false,
            workspace_bytes: None,
            guidance: "Preview only. Check the authors and bounds before running with --check and a fresh --output directory.",
        },
    })
}

impl Plan {
    pub(crate) fn with_monitor(mut self, enabled: bool) -> Result<Self> {
        if enabled {
            // Reject incompatible evidence before opening a publisher connection.
            for scan in &self.previous {
                history::validate_scan(scan)?;
            }
        }
        self.report.monitor_enabled = enabled;
        Ok(self)
    }

    pub(crate) fn preview(self) -> Report {
        self.report
    }

    pub(crate) fn run(self, output: &Path, proxy: Option<&str>) -> Result<Report> {
        let http = Http::routed(proxy)?;
        let origin = Url::parse("https://huggingface.co")
            .map_err(|e| Error::new("invalid_url", e.to_string()))?;
        self.execute(output, &http, &origin, crate::network::label(proxy))
    }

    fn execute(self, output: &Path, http: &Http, origin: &Url, route: &str) -> Result<Report> {
        let mut report = self.report;
        let mut history = report.monitor_enabled.then(|| history::Report::new(2));
        let scans = output.join("scans");
        let changes = output.join("changes");
        batch::create_output(output)?;
        batch::create_output(&scans)?;
        let marker = scans.join(".incomplete");
        save_json(
            &marker,
            &"Refresh incomplete. Retain the previous baseline.",
        )?;
        batch::create_output(&changes)?;
        report.mode = "check";
        report.empty_files.clear();
        report.output_created = true;
        report.guidance = "Keep earlier evidence. Partial scans cover only a bounded window. Missing rows never establish removal.";
        for (item, old) in report.scans.iter_mut().zip(self.previous) {
            if !report.ok {
                item.status = "skipped";
                continue;
            }
            report.network_contact = true;
            let current = match scan_with_policy(http, origin, route, &old.query, old.sort, true) {
                Ok(scan) => scan,
                Err(err) => {
                    report.ok = false;
                    item.status = "failed";
                    item.error_code = Some(err.code);
                    item.retry_after_seconds = err.retry_after_seconds;
                    report.guidance = "Refresh stopped. Keep the previous baseline and retry later in a new directory.";
                    continue;
                }
            };
            // The fixed publisher origin is loopback only in fixture tests.
            #[cfg(test)]
            let current = DiscoverySnapshot {
                publisher_host: "huggingface.co".into(),
                ..current
            };
            let diff = compare_snapshots(&old, &current)?;
            save_snapshot(&scans.join(&item.file_name), &current)?;
            save_json(&changes.join(&item.file_name), &diff)?;
            report.observed_rows += current.candidates.len();
            if current.candidates.is_empty() {
                report.empty_files.push(item.file_name.clone());
            }
            item.status = if current.partial {
                report.partial_scans += 1;
                "partial"
            } else {
                "complete"
            };
            item.result = Some(Observation {
                current_at_utc: current.retrieved_at_utc.clone(),
                pages_fetched: current.pages_fetched,
                rows: current.candidates.len(),
                changes: diff.changes.len(),
                unchanged: diff.unchanged,
                not_observed: diff.not_observed,
            });
            if let Some(history) = &mut history {
                // Consume the exact pair used for the diff. Never reopen a mutable baseline.
                history.add_series(&item.file_name, [Ok(old), Ok(current)].into_iter())?;
            }
        }
        if report.ok
            && let Some(history) = history
        {
            let monitor = history::monitor::from_history(history)?;
            save_json(&output.join("monitor.json"), &monitor)?;
            report.monitor_event_count = Some(monitor.event_count);
            report.monitor_restriction_count = Some(monitor.restriction_count);
        }
        if report.ok && report.observed_rows > report.inbox_row_limit {
            report.guidance = "The run exceeds the inbox row limit. Inspect smaller groups with repeated --snapshot arguments. Retain previous scans.";
        }
        save_json(&output.join("refresh.json"), &report)?;
        if report.ok {
            fs::remove_file(marker).map_err(|_| {
                Error::new("snapshot_write_failed", "cannot finalize scan directory")
            })?;
        }
        Ok(report)
    }
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec![format!(
        "Publisher refresh  {}  {} scans, up to {} pages",
        report.mode, report.scan_count, report.max_pages_total
    )];
    for scan in &report.scans {
        let mut row = format!(
            "  {}  {}  {} per page, up to {} pages",
            scan.file_name, scan.status, scan.limit, scan.max_pages
        );
        if scan.previous_rows == 0 {
            row.push_str("  empty baseline");
        }
        if scan.previous_partial {
            row.push_str("  previous scan partial");
        }
        if let Some(result) = &scan.result {
            row.push_str(&format!(
                "  {} rows, {} changes, {} not observed",
                result.rows, result.changes, result.not_observed
            ));
        }
        if let Some(code) = scan.error_code {
            row.push_str(&format!("  {code}"));
        }
        if let Some(delay) = scan.retry_after_seconds {
            row.push_str(&format!("  retry after {delay}s"));
        }
        lines.push(row);
    }
    if report.monitor_enabled {
        lines.push(match report.monitor_event_count {
            Some(count) => format!("Monitor  {count} events in monitor.json"),
            None if report.ok => "Monitor  compare both runs after a successful refresh".into(),
            None => "Monitor  incomplete refresh, no comparison saved".into(),
        });
    }
    if let Some(count) = report.monitor_restriction_count {
        lines.push(format!("New restrictions on {count} repositories"));
    }
    if !report.empty_files.is_empty() {
        lines.push("Empty scans returned no listings. Check the publisher name and capitalization before relying on this window.".into());
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}

#[cfg(test)]
mod tests;
