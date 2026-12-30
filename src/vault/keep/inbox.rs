//! A private publisher backlog. Observations confer no transfer authority.
use super::{
    Entry, Preferences, Publisher, Report,
    discovery::{self, Lead, Observations},
    prepare, process, scan, store, watch,
};
use crate::{
    Config, Error, Result,
    validation::{normalize_repo, validate_hex},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const MAX_PINS: usize = 4096;
const PASS_LIMIT: usize = 128;
type Key = (String, String);
pub(super) type Tasks = BTreeMap<Key, String>;

#[derive(Serialize)]
pub(super) struct Summary {
    pub(super) scan_only: bool,
    pub(super) queued: usize,
    pub(super) added: usize,
    pub(super) removed: usize,
    last_scan_utc_seconds: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Queue {
    schema_version: u32,
    publisher_scope: String,
    last_scan_utc_seconds: Option<u64>,
    pins: Vec<Lead>,
}

fn invalid() -> Error {
    Error::new(
        "invalid_usage",
        "Invalid publisher inbox or different publisher rules. Check the private directory and use a separate inbox for changed rules.",
    )
}

fn key(lead: &Lead) -> Key {
    (lead.repo.to_ascii_lowercase(), lead.revision.clone())
}

fn excluded(prefs: &Preferences, lead: &Lead) -> bool {
    prefs
        .exclude
        .iter()
        .any(|r| r.eq_ignore_ascii_case(&lead.repo))
}

impl Queue {
    fn load(bytes: Option<Vec<u8>>, prefs: &Preferences) -> Result<Self> {
        let scope =
            crate::plan::digest(&serde_json::to_vec(&prefs.publishers).map_err(|_| invalid())?);
        let Some(bytes) = bytes else {
            return Ok(Self {
                schema_version: 1,
                publisher_scope: scope,
                last_scan_utc_seconds: None,
                pins: Vec::new(),
            });
        };
        let q: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let mut seen = BTreeSet::new();
        if q.schema_version != 1
            || q.publisher_scope != scope
            || q.pins.len() > MAX_PINS
            || q.last_scan_utc_seconds.is_none()
            || q.pins.iter().any(|lead| {
                normalize_repo(&lead.repo).as_deref().ok() != Some(lead.repo.as_str())
                    || validate_hex(&lead.revision, 40).is_err()
                    || !prefs.publishers.iter().any(|p| p.matches(lead))
                    || !seen.insert(key(lead))
            })
        {
            return Err(invalid());
        }
        Ok(q)
    }

    fn encode(&self) -> Result<Vec<u8>> {
        if self.pins.len() > MAX_PINS {
            return Err(Error::new(
                "invalid_usage",
                "The publisher inbox would exceed 4096 pins. Drain it before scanning again.",
            ));
        }
        serde_json::to_vec(self).map_err(|_| invalid())
    }

    fn summary(&self, scan_only: bool) -> Summary {
        Summary {
            scan_only,
            queued: self.pins.len(),
            added: 0,
            removed: 0,
            last_scan_utc_seconds: self.last_scan_utc_seconds,
        }
    }

    fn merge(
        &mut self,
        prefs: &Preferences,
        leads: Vec<Lead>,
        seen: &Observations,
        now: u64,
    ) -> Result<Summary> {
        if self.last_scan_utc_seconds.is_some_and(|last| last > now) {
            return Err(Error::new(
                "invalid_clock",
                "Inbox contains a newer scan. Check the clock and avoid overlapping scans.",
            ));
        }
        let before = self.pins.len();
        self.pins
            .retain(|l| !seen.vetoed(&l.repo) && !excluded(prefs, l));
        let removed = before - self.pins.len();
        let mut known: BTreeSet<_> = self.pins.iter().map(key).collect();
        let old = self.pins.len();
        for lead in leads {
            if !excluded(prefs, &lead) && known.insert(key(&lead)) {
                self.pins.push(lead);
            }
        }
        self.last_scan_utc_seconds = Some(now);
        Ok(Summary {
            removed,
            added: self.pins.len() - old,
            ..self.summary(true)
        })
    }

    fn acknowledge(&mut self, results: &[Entry]) -> Summary {
        let mut outcomes = BTreeMap::new();
        for entry in results {
            if let Some(revision) = &entry.revision {
                outcomes.insert(
                    (entry.repo.to_ascii_lowercase(), revision.clone()),
                    entry.outcome,
                );
            }
        }
        let before = self.pins.len();
        let mut retry = vec![];
        self.pins
            .retain(|lead| match outcomes.get(&key(lead)).copied() {
                Some("sealed" | "revision_recorded" | "declined" | "excluded") => false,
                None | Some("paused" | "deferred_slice") => true,
                Some(_) => {
                    retry.push(lead.clone());
                    false
                }
            });
        self.pins.extend(retry);
        Summary {
            removed: before - self.pins.len(),
            ..self.summary(false)
        }
    }
}

pub(crate) fn with_inbox(
    cfg: &Config,
    prefs: Preferences,
    apply: bool,
    dir: &Path,
    scan_only: bool,
) -> Result<Report> {
    execute(cfg, prefs, apply, dir, scan_only, |p, seen| {
        discovery::discover(cfg, &p.author, p.limit, seen)
    })
}

fn execute(
    cfg: &Config,
    prefs: Preferences,
    apply: bool,
    dir: &Path,
    scan_only: bool,
    list: impl FnMut(&Publisher, &mut Observations) -> Result<Vec<Lead>>,
) -> Result<Report> {
    if !prefs.models.is_empty() || prefs.publishers.is_empty() {
        return Err(Error::new(
            "invalid_usage",
            "Use publisher-only preferences with an inbox. Keep explicit models in a separate pass.",
        ));
    }
    let mut report = prepare(cfg, prefs, apply, true)?;
    let queue = Queue::load(store::read(cfg, dir)?, &report.preferences)?;
    report.inbox = Some(queue.summary(scan_only));
    let now = watch::unix_now()?;
    if queue.last_scan_utc_seconds.is_some_and(|last| last > now) {
        return Err(Error::new(
            "invalid_clock",
            "Check the clock. The saved publisher scan is in the future.",
        ));
    }
    if !scan_only && queue.last_scan_utc_seconds.is_none() {
        return Err(Error::new(
            "invalid_usage",
            "No saved publisher scan. Run keep --scan-to with --apply first.",
        ));
    }
    if !apply {
        if !scan_only {
            for model in discovery::interleave(&[], queue.pins.into_iter(), now)
                .into_iter()
                .take(PASS_LIMIT)
            {
                let mut entry = Entry::new(model.repo);
                entry.revision = model.revision;
                entry.outcome = if report
                    .preferences
                    .exclude
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&entry.repo))
                {
                    "excluded"
                } else {
                    "queued"
                };
                report.results.push(entry);
            }
        }
        return Ok(report);
    }
    if !crate::download_window::allows(&cfg.schedule.download_window_utc, now)? {
        return Err(Error::new(
            "download_window_closed",
            "Retry keep within the configured download window.",
        ));
    }
    if scan_only {
        let (leads, seen, _) = scan(&mut report, list);
        // Never hold the inbox lock over network I/O. Re-read to avoid
        // resurrecting unrelated entries acknowledged while the scan ran.
        store::update(cfg, dir, |bytes| {
            let mut current = Queue::load(bytes, &report.preferences)?;
            report.inbox = Some(current.merge(&report.preferences, leads, &seen, now)?);
            current.encode()
        })?;
        return Ok(report);
    }

    let tasks: Tasks = queue
        .pins
        .iter()
        .map(|l| {
            (
                (l.repo.clone(), l.revision.clone()),
                l.task.clone().unwrap_or_default(),
            )
        })
        .collect();
    let mut models = discovery::interleave(&[], queue.pins.into_iter(), now);
    models.truncate(PASS_LIMIT);
    process(cfg, &mut report, models, Some(&tasks));
    if !report.results.is_empty() {
        store::update(cfg, dir, |bytes| {
            let mut current = Queue::load(Some(bytes.ok_or_else(invalid)?), &report.preferences)?;
            report.inbox = Some(current.acknowledge(&report.results));
            current.encode()
        })?;
    }
    Ok(report)
}

#[cfg(test)]
mod scan_tests;
#[cfg(test)]
mod tests;
