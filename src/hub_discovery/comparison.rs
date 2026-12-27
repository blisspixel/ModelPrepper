//! Compare two observations. An omitted row supplies no evidence of removal.
use super::{DiscoveryCandidate, DiscoveryQuery, DiscoverySnapshot, DiscoverySort};
use crate::{Error, Result};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionChange {
    NewlyObserved,
    CommitChanged,
    SameCommit,
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct DiscoveryChange<'a> {
    pub candidate: &'a DiscoveryCandidate,
    pub revision: RevisionChange,
    pub previous_commit: Option<&'a str>,
    pub previous_gated: Option<bool>,
    pub previous_private: Option<bool>,
    pub access_flags_changed: bool,
}

#[derive(Debug, Serialize)]
pub struct DiscoveryComparison<'a> {
    pub schema_version: u32,
    pub publisher_host: &'a str,
    pub query: &'a DiscoveryQuery,
    pub sort: DiscoverySort,
    pub previous_at_utc: &'a str,
    pub current_at_utc: &'a str,
    pub previous_partial: bool,
    pub current_partial: bool,
    pub unchanged: usize,
    pub not_observed: usize,
    pub changes: Vec<DiscoveryChange<'a>>,
    pub network_contact: bool,
    pub ranked: bool,
    pub absence_implies_removal: bool,
    pub license_verified: bool,
    pub transfer_authorized: bool,
    pub guidance: &'static str,
}

impl DiscoverySnapshot {
    pub(crate) fn check_scope(
        &self,
        query: &DiscoveryQuery,
        sort: Option<DiscoverySort>,
        host: &str,
    ) -> Result<DiscoverySort> {
        if let Some(order) = self.sort
            && Some(order) == sort
            && self.publisher_host == host
            && &self.query == query
        {
            return Ok(order);
        }
        Err(Error::new(
            "invalid_discovery_snapshot",
            "compare chronological snapshots with the same publisher, filters, sort, limit and page count",
        ))
    }
}

pub fn compare_snapshots<'a>(
    previous: &'a DiscoverySnapshot,
    current: &'a DiscoverySnapshot,
) -> Result<DiscoveryComparison<'a>> {
    let sort = previous.check_scope(&current.query, current.sort, &current.publisher_host)?;
    if previous.retrieved_at_utc > current.retrieved_at_utc {
        return Err(Error::new(
            "invalid_discovery_snapshot",
            "the previous scan is newer than the current scan",
        ));
    }
    let mut prior: BTreeMap<_, _> = previous
        .candidates
        .iter()
        .map(|item| (&item.repo_id, item))
        .collect();
    let mut changes = Vec::new();
    for candidate in &current.candidates {
        let old = prior.remove(&candidate.repo_id);
        let access_flags_changed =
            old.is_some_and(|row| row.gated != candidate.gated || row.private != candidate.private);
        let previous_commit = old.and_then(|row| row.commit.as_deref());
        let revision = match (old, previous_commit, candidate.commit.as_deref()) {
            (None, _, _) => RevisionChange::NewlyObserved,
            (_, Some(a), Some(b)) if a != b => RevisionChange::CommitChanged,
            (_, Some(_), Some(_)) if access_flags_changed => RevisionChange::SameCommit,
            (_, Some(_), Some(_)) => continue,
            _ => RevisionChange::Unknown,
        };
        changes.push(DiscoveryChange {
            candidate,
            revision,
            previous_commit,
            previous_gated: old.map(|row| row.gated),
            previous_private: old.map(|row| row.private),
            access_flags_changed,
        });
    }
    Ok(DiscoveryComparison {
        schema_version: 1,
        publisher_host: &current.publisher_host,
        query: &current.query,
        sort,
        previous_at_utc: &previous.retrieved_at_utc,
        current_at_utc: &current.retrieved_at_utc,
        previous_partial: previous.partial,
        current_partial: current.partial,
        unchanged: current.candidates.len() - changes.len(),
        not_observed: prior.len(),
        changes,
        network_contact: current.network_contact,
        ranked: false,
        absence_implies_removal: false,
        license_verified: false,
        transfer_authorized: false,
        guidance: "Compare publisher files and terms before approval. A commit can change without new weights. An absent result does not prove removal.",
    })
}
