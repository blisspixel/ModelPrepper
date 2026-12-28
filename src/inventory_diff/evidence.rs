//! Join dated publisher observations to matching paths in one candidate inventory.
use super::{Role, Side, group_paths, index, input, license_evidence_changed, terms_files_changed};
use crate::{
    Error, Result,
    present::role_word,
    scout::{self, Access, Observation},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    reference: Side,
    candidate: Side,
    license_evidence_changed: bool,
    terms_files_changed: Option<bool>,
    known_identities: usize,
    matched_identities: usize,
    linked_identities: usize,
    conflicting_paths: usize,
    unobserved_paths: usize,
    unsupported_paths: usize,
    unknown_paths: Vec<Unknown>,
    identities: Vec<Identity>,
    network_contact: bool,
    vault_mutated: bool,
    license_verified: bool,
    payloads_verified: bool,
    transfer_authorized: bool,
    ranked: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Unknown {
    role: Role,
    path: String,
}

#[derive(Serialize)]
struct Identity {
    role: Role,
    sha256: String,
    size_bytes: u64,
    reference_paths: Vec<String>,
    candidate_paths: Vec<CandidatePath>,
}

#[derive(Serialize)]
struct CandidatePath {
    path: String,
    status: &'static str,
    observation: Option<Observation>,
}

impl CandidatePath {
    fn new(path: String, observation: Option<Observation>, hash: &str, size: u64) -> Self {
        let status = match observation.as_ref().map(|o| &o.access) {
            None if !scout::Target::supports(&path) => "unsupported",
            None => "unobserved",
            Some(Access::Linked { sha256, size_bytes })
                if sha256 == hash && *size_bytes == size =>
            {
                "linked"
            }
            Some(Access::Linked { .. }) => "identity_conflict",
            Some(Access::Gated) => "gated",
            Some(Access::EntryMissing) => "entry_missing",
            Some(Access::RevisionMissing) => "revision_missing",
            Some(Access::Unknown) => unreachable!("saved observations are conclusive"),
        };
        Self {
            path,
            status,
            observation,
        }
    }
}

fn invalid() -> Error {
    Error::new(
        "invalid_scout_report",
        "Supply up to 256 distinct live scout reports for matching candidate paths.",
    )
}

pub(crate) fn build(reference: &Path, candidate: &Path, scouts: &[PathBuf]) -> Result<Report> {
    if scouts.len() > 256 {
        return Err(invalid());
    }
    let mut sizes = BTreeMap::new();
    let (reference, old) = index(input::load(reference)?.inventory, &mut sizes)?;
    let (candidate, new) = index(input::load(candidate)?.inventory, &mut sizes)?;
    if reference.repo_id == candidate.repo_id
        && reference.resolved_revision == candidate.resolved_revision
    {
        return Err(Error::new(
            "invalid_inventory",
            "reference and candidate pins must be distinct",
        ));
    }
    let mut observations = BTreeMap::new();
    for path in scouts {
        let (file, observation) =
            scout::candidate_observation(path, &candidate.repo_id, &candidate.resolved_revision)?;
        if observations.insert(file, observation).is_some() {
            return Err(invalid());
        }
    }

    let mut unknown_paths = Vec::new();
    let mut identities = Vec::new();
    for role in [Role::Weight, Role::Projector] {
        let (wanted, unknown) = group_paths(&old, role);
        unknown_paths.extend(unknown.into_iter().map(|path| Unknown { role, path }));
        let (mut locations, _) = group_paths(&new, role);
        for (sha256, reference_paths) in wanted {
            let size_bytes = sizes[&sha256];
            let candidate_paths = locations
                .remove(&sha256)
                .unwrap_or_default()
                .into_iter()
                .map(|path| {
                    let observation = observations.remove(&path);
                    CandidatePath::new(path, observation, &sha256, size_bytes)
                })
                .collect();
            identities.push(Identity {
                role,
                sha256,
                size_bytes,
                reference_paths,
                candidate_paths,
            });
        }
    }
    // Never silently ignore observations for other files or roles.
    if !observations.is_empty() {
        return Err(invalid());
    }
    let count_paths = |status| {
        identities
            .iter()
            .flat_map(|i| &i.candidate_paths)
            .filter(|p| p.status == status)
            .count()
    };
    Ok(Report {
        schema_version: 1,
        license_evidence_changed: license_evidence_changed(&reference, &candidate),
        terms_files_changed: terms_files_changed(&old, &new),
        reference,
        candidate,
        known_identities: identities.len(),
        matched_identities: identities
            .iter()
            .filter(|i| !i.candidate_paths.is_empty())
            .count(),
        linked_identities: identities
            .iter()
            .filter(|i| i.candidate_paths.iter().any(|p| p.status == "linked"))
            .count(),
        conflicting_paths: count_paths("identity_conflict"),
        unobserved_paths: count_paths("unobserved"),
        unsupported_paths: count_paths("unsupported"),
        unknown_paths,
        identities,
        network_contact: false,
        vault_mutated: false,
        license_verified: false,
        payloads_verified: false,
        transfer_authorized: false,
        ranked: false,
        workspace_bytes: None,
        guidance: "Saved observations are untrusted historical evidence. Check current access, terms, complete file sets and actual bytes before relying on any match.",
    })
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec!["Offline recovery evidence".to_owned()];
    for (label, side) in [
        ("Reference", &report.reference),
        ("Candidate", &report.candidate),
    ] {
        lines.push(format!(
            "{label}  {}@{}  reported license {}  gated {}  private {}",
            side.repo_id, side.resolved_revision, side.license_id, side.gated, side.private
        ));
    }
    lines.push(format!(
        "License evidence changed {}  terms files changed {}",
        report.license_evidence_changed,
        report
            .terms_files_changed
            .map_or("unknown", |changed| if changed { "yes" } else { "no" })
    ));
    lines.push(format!(
        "{} known identities  {} matched  {} with matching links on record",
        report.known_identities, report.matched_identities, report.linked_identities
    ));
    lines.push(format!(
        "{} conflicting paths  {} unobserved  {} unsupported",
        report.conflicting_paths, report.unobserved_paths, report.unsupported_paths
    ));
    for unknown in &report.unknown_paths {
        lines.push(format!(
            "{}  unknown SHA-256  {}",
            role_word(unknown.role),
            unknown.path
        ));
    }
    for identity in &report.identities {
        lines.push(format!(
            "{}  {}  {} B",
            role_word(identity.role),
            identity.sha256,
            identity.size_bytes
        ));
        for path in &identity.reference_paths {
            lines.push(format!("  reference  {path}"));
        }
        if identity.candidate_paths.is_empty() {
            lines.push("  no candidate match".into());
        }
        for candidate in &identity.candidate_paths {
            let date = candidate
                .observation
                .as_ref()
                .map_or("", |o| o.observed_utc.as_str());
            lines.push(format!(
                "  {}  {date}  {}",
                candidate.status, candidate.path
            ));
        }
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
