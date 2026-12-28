//! Compare pinned payload claims in batches, recording each path once.
use super::{Files, Role, Side, group_paths, index, input};
use crate::{Error, Result, present::role_word};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    references: Vec<Reference>,
    candidates: Vec<Side>,
    identities: Vec<Identity>,
    network_contact: bool,
    vault_mutated: bool,
    license_verified: bool,
    transfer_authorized: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Reference {
    source: Side,
    coverage: &'static str,
    known_identities: usize,
    matched_identities: usize,
    unknown_paths: Vec<Unknown>,
    full_candidates: Vec<usize>,
    partial_candidates: Vec<Partial>,
}

#[derive(Serialize)]
struct Unknown {
    role: Role,
    path: String,
}

#[derive(Serialize)]
struct Partial {
    candidate_index: usize,
    matched_identities: usize,
}

#[derive(Serialize)]
struct Identity {
    role: Role,
    sha256: String,
    size_bytes: u64,
    references: Vec<Location>,
    candidates: Vec<Location>,
}

#[derive(Serialize)]
struct Location {
    index: usize,
    paths: Vec<String>,
}

fn invalid(message: &'static str) -> Error {
    Error::new("invalid_inventory", message)
}

#[derive(Default)]
struct Counts {
    known: usize,
    matched: usize,
    by_candidate: BTreeMap<usize, usize>,
    unknown: Vec<Unknown>,
}

impl Counts {
    fn summarize(self, source: Side) -> Reference {
        let mut full_candidates = Vec::new();
        let mut partial_candidates = Vec::new();
        for (candidate_index, matched_identities) in self.by_candidate {
            if self.unknown.is_empty() && matched_identities == self.known {
                full_candidates.push(candidate_index);
            } else {
                partial_candidates.push(Partial {
                    candidate_index,
                    matched_identities,
                });
            }
        }
        let coverage = if !self.unknown.is_empty() {
            "unknown"
        } else if self.known == 0 {
            "no_payload"
        } else if self.matched < self.known {
            "missing"
        } else if full_candidates.is_empty() {
            "split_pins"
        } else {
            "single_pin"
        };
        Reference {
            source,
            coverage,
            known_identities: self.known,
            matched_identities: self.matched,
            unknown_paths: self.unknown,
            full_candidates,
            partial_candidates,
        }
    }
}

pub(crate) fn build(references: &[PathBuf], candidates: &[PathBuf]) -> Result<Report> {
    if !(1..=64).contains(&references.len()) || !(1..=64).contains(&candidates.len()) {
        return Err(invalid("supply 1 to 64 references and 1 to 64 candidates"));
    }
    let mut sizes = BTreeMap::new();
    let mut pins = BTreeSet::new();
    let mut remaining = 50_000usize;
    let mut load = |paths: &[PathBuf]| -> Result<Vec<(Side, Files)>> {
        let mut sources = BTreeMap::new();
        for path in paths {
            let inventory = input::load(path)?.inventory;
            remaining = remaining
                .checked_sub(inventory.files.len())
                .ok_or_else(|| invalid("recovery-candidates accepts up to 50000 files in total"))?;
            let (source, files) = index(inventory, &mut sizes)?;
            let pin = (source.repo_id.clone(), source.resolved_revision.clone());
            if !pins.insert(pin.clone()) {
                return Err(invalid(
                    "each repository and revision pair must be distinct",
                ));
            }
            sources.insert(pin, (source, files));
        }
        Ok(sources.into_values().collect())
    };
    let references = load(references)?;
    let candidates = load(candidates)?;
    let mut counts: Vec<_> = references.iter().map(|_| Counts::default()).collect();
    let mut identities = Vec::new();
    for role in [Role::Weight, Role::Projector] {
        let mut wanted = BTreeMap::new();
        for (index, (_, files)) in references.iter().enumerate() {
            let (groups, unknown) = group_paths(files, role);
            counts[index]
                .unknown
                .extend(unknown.into_iter().map(|path| Unknown { role, path }));
            counts[index].known += groups.len();
            for (sha256, paths) in groups {
                let identity = wanted.entry(sha256.clone()).or_insert_with(|| Identity {
                    role,
                    size_bytes: sizes[&sha256],
                    sha256,
                    references: Vec::new(),
                    candidates: Vec::new(),
                });
                identity.references.push(Location { index, paths });
            }
        }
        for (index, (_, files)) in candidates.iter().enumerate() {
            for (sha256, paths) in group_paths(files, role).0 {
                if let Some(identity) = wanted.get_mut(&sha256) {
                    identity.candidates.push(Location { index, paths });
                }
            }
        }
        for identity in wanted.into_values() {
            for reference in &identity.references {
                let count = &mut counts[reference.index];
                count.matched += usize::from(!identity.candidates.is_empty());
                for candidate in &identity.candidates {
                    *count.by_candidate.entry(candidate.index).or_default() += 1;
                }
            }
            identities.push(identity);
        }
    }
    Ok(Report {
        schema_version: 1,
        references: references
            .into_iter()
            .zip(counts)
            .map(|((source, _), count)| count.summarize(source))
            .collect(),
        candidates: candidates.into_iter().map(|(source, _)| source).collect(),
        identities,
        network_contact: false,
        vault_mutated: false,
        license_verified: false,
        transfer_authorized: false,
        workspace_bytes: None,
        guidance: "Untrusted weight and projector metadata only. Check access, terms, complete file sets and bytes separately. No recovery or transfer authorized.",
    })
}

fn describe(label: &str, i: usize, source: &Side) -> String {
    format!(
        "{label} [{i}] {}@{}  reported license {} ({:?}), gated {}, private {}",
        source.repo_id,
        source.resolved_revision,
        source.license_id,
        source.reported_license_status,
        source.gated,
        source.private
    )
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec!["Offline recovery candidates".to_owned()];
    for (i, source) in report.candidates.iter().enumerate() {
        lines.push(describe("Candidate", i, source));
    }
    for (i, row) in report.references.iter().enumerate() {
        lines.push(describe("Reference", i, &row.source));
        lines.push(format!(
            "  {}  matched {} of {} known identities  full candidate indexes {:?}",
            row.coverage, row.matched_identities, row.known_identities, row.full_candidates
        ));
        for partial in &row.partial_candidates {
            lines.push(format!(
                "  partial candidate [{}]  {} matches",
                partial.candidate_index, partial.matched_identities
            ));
        }
        for item in &row.unknown_paths {
            lines.push(format!(
                "  unknown SHA-256  {}  {}",
                role_word(item.role),
                item.path
            ));
        }
    }
    for identity in &report.identities {
        lines.push(format!(
            "{}  {}  {} B",
            role_word(identity.role),
            identity.sha256,
            identity.size_bytes
        ));
        for (label, locations) in [
            ("reference", &identity.references),
            ("candidate", &identity.candidates),
        ] {
            for location in locations {
                for path in &location.paths {
                    lines.push(format!("  {label} [{}]  {path}", location.index));
                }
            }
        }
        if identity.candidates.is_empty() {
            lines.push("  no match in supplied candidates".into());
        }
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
