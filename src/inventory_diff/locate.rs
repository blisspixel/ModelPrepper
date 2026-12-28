//! Look up reported file identities without treating a match as a recovery.
use super::{Role, Side, index, input};
use crate::{Error, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Selection {
    Weight,
    Projector,
}

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    role: Role,
    reference: Side,
    candidates: Vec<Side>,
    weights: Vec<Weight>,
    unmatched_paths_without_sha256: Vec<String>,
    matched_weights: usize,
    unmatched_weights: usize,
    matched_bytes: u64,
    network_contact: bool,
    vault_mutated: bool,
    license_verified: bool,
    transfer_authorized: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct Weight {
    sha256: String,
    size_bytes: u64,
    reference_paths: Vec<String>,
    locations: Vec<Location>,
}

#[derive(Serialize)]
struct Location {
    candidate_index: usize,
    paths: Vec<String>,
}

fn invalid(message: &'static str) -> Error {
    Error::new("invalid_inventory", message)
}

pub(crate) fn find(
    reference: &Path,
    candidates: &[PathBuf],
    selection: Selection,
) -> Result<Report> {
    if !(1..=64).contains(&candidates.len()) {
        return Err(invalid("supply between 1 and 64 candidate inventories"));
    }
    let role = match selection {
        Selection::Weight => Role::Weight,
        Selection::Projector => Role::Projector,
    };
    let mut sizes = BTreeMap::new();
    let mut remaining = 50_000usize;
    let mut load = |path: &Path| {
        let inventory = input::load(path)?.inventory;
        remaining = remaining
            .checked_sub(inventory.files.len())
            .ok_or_else(|| invalid("locate-weights accepts up to 50000 files in total"))?;
        let (side, files) = index(inventory, &mut sizes)?;
        let (paths, unknown) = super::group_paths(&files, role);
        Ok::<_, Error>((side, paths, unknown))
    };
    let (reference, wanted, unmatched_paths_without_sha256) = load(reference)?;
    let mut sources = BTreeMap::new();
    for path in candidates {
        let (side, mut paths, _) = load(path)?;
        paths.retain(|hash, _| wanted.contains_key(hash));
        let key = (side.repo_id.clone(), side.resolved_revision.clone());
        if (side.repo_id == reference.repo_id
            && side.resolved_revision == reference.resolved_revision)
            || sources.insert(key, (side, paths)).is_some()
        {
            return Err(invalid(
                "each repository and revision pair must be distinct",
            ));
        }
    }
    let (candidates, mut matches): (Vec<_>, Vec<_>) = sources.into_values().unzip();
    let mut weights = Vec::new();
    let mut matched_bytes = 0u64;
    let mut matched_weights = 0;
    for (sha256, reference_paths) in wanted {
        let size_bytes = sizes[&sha256];
        let locations: Vec<_> = matches
            .iter_mut()
            .enumerate()
            .filter_map(|(candidate_index, paths)| {
                paths.remove(&sha256).map(|paths| Location {
                    candidate_index,
                    paths,
                })
            })
            .collect();
        if !locations.is_empty() {
            matched_weights += 1;
            matched_bytes = matched_bytes
                .checked_add(size_bytes)
                .ok_or_else(|| invalid("matched byte sum exceeds u64"))?;
        }
        weights.push(Weight {
            sha256,
            size_bytes,
            reference_paths,
            locations,
        });
    }
    Ok(Report {
        schema_version: 1,
        role,
        reference,
        candidates,
        matched_weights,
        unmatched_weights: weights.len() - matched_weights,
        weights,
        unmatched_paths_without_sha256,
        matched_bytes,
        network_contact: false,
        vault_mutated: false,
        license_verified: false,
        transfer_authorized: false,
        workspace_bytes: None,
        guidance: "Untrusted metadata only. A match does not establish access, custody or model completeness. Check the source, terms and full file set before review.",
    })
}

pub(crate) fn render(report: &Report) -> String {
    let mut lines = vec![
        format!(
            "Offline {} lookup  {}@{}",
            crate::present::role_word(report.role),
            report.reference.repo_id,
            report.reference.resolved_revision
        ),
        format!(
            "{} distinct hashes matched ({}), {} unmatched, {} reference paths without SHA-256",
            report.matched_weights,
            crate::present::human_pair(report.matched_bytes),
            report.unmatched_weights,
            report.unmatched_paths_without_sha256.len()
        ),
    ];
    for (i, side) in report.candidates.iter().enumerate() {
        lines.push(format!(
            "  [{i}] {}@{}  reported license {}, gated {}, private {}",
            side.repo_id, side.resolved_revision, side.license_id, side.gated, side.private
        ));
    }
    for weight in &report.weights {
        lines.push(format!("{}  {} B", weight.sha256, weight.size_bytes));
        for path in &weight.reference_paths {
            lines.push(format!("  reference  {path}"));
        }
        if weight.locations.is_empty() {
            lines.push("  no match in supplied candidates".into());
        }
        for location in &weight.locations {
            for path in &location.paths {
                lines.push(format!("  [{}]  {path}", location.candidate_index));
            }
        }
    }
    for path in &report.unmatched_paths_without_sha256 {
        lines.push(format!("  unknown SHA-256  {path}"));
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
