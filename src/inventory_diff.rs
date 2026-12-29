//! Offline comparison of reported identities. Never read weights or open a vault.
pub(crate) mod evidence;
mod input;
pub(crate) mod locate;
pub(crate) mod recovery;

use crate::{
    Error, Inventory, Result,
    inventory::{EvidenceStatus, HashAlgorithm, Role, SourceFile},
};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Serialize)]
pub(crate) struct Comparison {
    schema_version: u32,
    previous: Side,
    current: Side,
    same_repo_name: bool,
    hub_repo_id_changed: Option<bool>,
    hub_created_at_changed: Option<bool>,
    access_flags_changed: bool,
    license_evidence_changed: bool,
    terms_files_changed: Option<bool>,
    base_changed: bool,
    layout_changed: bool,
    tokenizer_directory_changed: bool,
    unchanged: usize,
    unclassified_safetensors_to_review: Vec<String>,
    changes: Vec<Change>,
    shared_weights: Vec<SharedWeight>,
    shared_weight_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_gguf: Option<SelectedGguf>,
    network_contact: bool,
    vault_mutated: bool,
    license_verified: bool,
    transfer_authorized: bool,
    workspace_bytes: Option<u64>,
    guidance: &'static str,
}

impl Comparison {
    pub(crate) fn selection_matches(&self) -> bool {
        self.selected_gguf
            .as_ref()
            .is_some_and(|s| s.same_paths_and_payloads == Some(true))
    }
}

#[derive(Serialize)]
struct SelectedGguf {
    paths: Vec<String>,
    previous_bytes: u64,
    same_paths_and_payloads: Option<bool>,
    changed_paths: Vec<String>,
    unknown_paths: Vec<String>,
}

fn compare_selection(files: Vec<SourceFile>, current: &Files) -> Result<SelectedGguf> {
    let mut paths = Vec::new();
    let mut previous_bytes = 0_u64;
    let mut changed_paths = Vec::new();
    let mut unknown_paths = Vec::new();
    for old in files {
        previous_bytes = previous_bytes
            .checked_add(old.size_bytes)
            .ok_or_else(|| Error::new("size_overflow", "selected GGUF byte sum exceeds u64"))?;
        let new = current.get(&old.path);
        if new.is_none_or(|file| file.role != old.role || file.size_bytes != old.size_bytes) {
            changed_paths.push(old.path.clone());
        } else {
            // Only matching SHA-256 claims support a positive payload comparison.
            match (
                old.upstream_hash.as_ref(),
                new.and_then(|f| f.upstream_hash.as_ref()),
            ) {
                (Some(a), Some(b)) if a.algorithm == b.algorithm && a.value != b.value => {
                    changed_paths.push(old.path.clone())
                }
                (Some(a), Some(b))
                    if a.algorithm == HashAlgorithm::Sha256
                        && b.algorithm == HashAlgorithm::Sha256 => {}
                _ => unknown_paths.push(old.path.clone()),
            }
        }
        paths.push(old.path);
    }
    let same_paths_and_payloads = if !changed_paths.is_empty() {
        Some(false)
    } else {
        unknown_paths.is_empty().then_some(true)
    };
    Ok(SelectedGguf {
        paths,
        previous_bytes,
        same_paths_and_payloads,
        changed_paths,
        unknown_paths,
    })
}

#[derive(Serialize)]
struct Side {
    repo_id: String,
    resolved_revision: String,
    gated: bool,
    private: bool,
    license_id: String,
    reported_license_status: EvidenceStatus,
    license_paths: Vec<String>,
    weight_paths: usize,
    weights_without_sha256: usize,
    unclassified_safetensors_paths: usize,
}

#[derive(Serialize)]
struct SharedWeight {
    sha256: String,
    size_bytes: u64,
    previous_paths: Vec<String>,
    current_paths: Vec<String>,
}

#[derive(Serialize)]
struct Change {
    path: String,
    status: Status,
    previous: Option<SourceFile>,
    current: Option<SourceFile>,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Added,
    Absent,
    Changed,
    Unknown,
    MetadataChanged,
}

fn status(a: Option<&SourceFile>, b: Option<&SourceFile>) -> Option<Status> {
    let Some(a) = a else {
        return Some(Status::Added);
    };
    let Some(b) = b else {
        return Some(Status::Absent);
    };
    if a.size_bytes != b.size_bytes {
        return Some(Status::Changed);
    }
    match (&a.upstream_hash, &b.upstream_hash) {
        (Some(x), Some(y)) if x.algorithm == y.algorithm => {
            if x.value != y.value {
                Some(Status::Changed)
            } else if a.role != b.role || a.required != b.required {
                Some(Status::MetadataChanged)
            } else {
                None
            }
        }
        _ => Some(Status::Unknown),
    }
}

type Files = BTreeMap<String, SourceFile>;
type Weights = BTreeMap<String, Vec<String>>;

fn index(inventory: Inventory, sizes: &mut BTreeMap<String, u64>) -> Result<(Side, Files)> {
    let mut files = Files::new();
    let mut weight_paths = 0;
    let mut weights_without_sha256 = 0;
    for file in inventory.files {
        // Validation gives Git object IDs and SHA-256 distinct fixed lengths.
        if let Some(hash) = &file.upstream_hash
            && let Some(size) = sizes.insert(hash.value.clone(), file.size_bytes)
            && size != file.size_bytes
        {
            return Err(Error::new(
                "invalid_inventory",
                "one reported hash has conflicting file sizes",
            ));
        }
        if file.role == Role::Weight {
            weight_paths += 1;
            if file
                .upstream_hash
                .as_ref()
                .is_none_or(|h| h.algorithm != HashAlgorithm::Sha256)
            {
                weights_without_sha256 += 1;
            }
        }
        files.insert(file.path.clone(), file);
    }
    let side = Side {
        repo_id: inventory.source.repo_id,
        resolved_revision: inventory.source.resolved_revision,
        gated: inventory.source.gated,
        private: inventory.source.private,
        license_id: inventory.license.license_id,
        reported_license_status: inventory.license.status,
        license_paths: inventory.license.paths,
        weight_paths,
        weights_without_sha256,
        unclassified_safetensors_paths: files
            .values()
            .filter(|f| f.unclassified_safetensors())
            .count(),
    };
    Ok((side, files))
}

fn group_paths(files: &Files, role: Role) -> (Weights, Vec<String>) {
    let mut paths = Weights::new();
    let mut unknown = Vec::new();
    for (path, file) in files {
        if file.role != role {
            continue;
        }
        match &file.upstream_hash {
            Some(hash) if hash.algorithm == HashAlgorithm::Sha256 => paths
                .entry(hash.value.clone())
                .or_default()
                .push(path.clone()),
            _ => unknown.push(path.clone()),
        }
    }
    (paths, unknown)
}

fn license_evidence_changed(previous: &Side, current: &Side) -> bool {
    previous.license_id != current.license_id
        || previous.reported_license_status != current.reported_license_status
        || previous.license_paths != current.license_paths
}

fn terms_files_changed(left: &Files, right: &Files) -> Option<bool> {
    let mut changed = Some(false);
    for file in left
        .values()
        .chain(right.values())
        .filter(|f| matches!(f.role, Role::License | Role::Notice | Role::Policy))
    {
        let old = left.get(&file.path);
        let new = right.get(&file.path);
        if old.map(|f| f.role) != new.map(|f| f.role) {
            return Some(true);
        }
        match status(old, new) {
            Some(Status::Changed) => return Some(true),
            Some(Status::Unknown) => changed = None,
            _ => {}
        }
    }
    changed
}

pub(crate) fn compare(previous: &Path, current: &Path, select: &[String]) -> Result<Comparison> {
    let a = input::load(previous)?;
    let b = input::load(current)?;
    let hub_repo_id_changed = a.hub_repo_id.zip(b.hub_repo_id).map(|(x, y)| x != y);
    let hub_created_at_changed = a.hub_created_at.zip(b.hub_created_at).map(|(x, y)| x != y);
    let (a, b) = (a.inventory, b.inventory);
    let base_changed = a.base != b.base;
    let layout_changed = a.layout != b.layout;
    let tokenizer_directory_changed = a.tokenizer_directory != b.tokenizer_directory;
    let mut sizes = BTreeMap::new();
    let selection = (!select.is_empty())
        .then(|| crate::plan::comparison_files(&a, select))
        .transpose()?;
    let (previous, mut left) = index(a, &mut sizes)?;
    let (current, mut right) = index(b, &mut sizes)?;
    let selected_gguf = selection
        .map(|files| compare_selection(files, &right))
        .transpose()?;
    let (old_weights, _) = group_paths(&left, Role::Weight);
    let (mut new_weights, _) = group_paths(&right, Role::Weight);
    let mut shared_weight_bytes = 0u64;
    let mut shared_weights = Vec::new();
    for (sha256, previous_paths) in old_weights {
        if let Some(current_paths) = new_weights.remove(&sha256) {
            let size_bytes = sizes[&sha256];
            shared_weight_bytes = shared_weight_bytes.checked_add(size_bytes).ok_or_else(|| {
                Error::new("invalid_inventory", "shared weight byte sum exceeds u64")
            })?;
            shared_weights.push(SharedWeight {
                sha256,
                size_bytes,
                previous_paths,
                current_paths,
            });
        }
    }
    let paths: std::collections::BTreeSet<_> = left.keys().chain(right.keys()).cloned().collect();
    let mut changes = Vec::new();
    let mut unclassified_safetensors_to_review = Vec::new();
    let mut unchanged = 0;
    let terms_files_changed = terms_files_changed(&left, &right);
    for path in paths {
        let old = left.remove(&path);
        let new = right.remove(&path);
        let Some(status) = status(old.as_ref(), new.as_ref()) else {
            unchanged += 1;
            continue;
        };
        if old
            .iter()
            .chain(&new)
            .any(SourceFile::unclassified_safetensors)
        {
            unclassified_safetensors_to_review.push(path.clone());
        }
        changes.push(Change {
            path,
            status,
            previous: old,
            current: new,
        });
    }
    Ok(Comparison {
        unclassified_safetensors_to_review,
        selected_gguf,
        schema_version: 1,
        same_repo_name: previous.repo_id == current.repo_id,
        hub_repo_id_changed,
        hub_created_at_changed,
        access_flags_changed: previous.gated != current.gated
            || previous.private != current.private,
        license_evidence_changed: license_evidence_changed(&previous, &current),
        previous,
        current,
        terms_files_changed,
        base_changed,
        layout_changed,
        tokenizer_directory_changed,
        unchanged,
        changes,
        shared_weights,
        shared_weight_bytes,
        network_contact: false,
        vault_mutated: false,
        license_verified: false,
        transfer_authorized: false,
        workspace_bytes: None,
        guidance: "Untrusted inventory comparison only. Check terms and complete file sets before review. Shared hashes do not prove custody, interchangeability or storage savings.",
    })
}

pub(crate) fn render(report: &Comparison) -> String {
    use crate::present::{human_pair, role_word};
    let mut lines = vec!["Offline inventory comparison".into()];
    if let Some(s) = &report.selected_gguf {
        let label = match s.same_paths_and_payloads {
            Some(true) => "matching SHA-256 and sizes",
            Some(false) => "paths, roles or payloads differ",
            None => "insufficient SHA-256 evidence",
        };
        lines.push(format!(
            "Selected GGUF  {} paths  {} previously  {label}",
            s.paths.len(),
            human_pair(s.previous_bytes)
        ));
        for (state, items) in [
            ("changed or absent", &s.changed_paths),
            ("unknown", &s.unknown_paths),
        ] {
            for path in items {
                lines.push(format!("  {state}  {path}"));
            }
        }
    }
    for (label, side) in [("Previous", &report.previous), ("Current", &report.current)] {
        lines.push(format!(
            "  {label}  {}@{}",
            side.repo_id, side.resolved_revision
        ));
        lines.push(format!(
            "    Reported license {} ({:?}), gated {}, private {}",
            side.license_id, side.reported_license_status, side.gated, side.private
        ));
        lines.push(format!(
            "    {} weight paths, {} without SHA-256",
            side.weight_paths, side.weights_without_sha256
        ));
        if side.unclassified_safetensors_paths > 0 {
            lines.push(format!(
                "    {} unclassified Safetensors paths outside the weight count",
                side.unclassified_safetensors_paths
            ));
        }
    }
    if !report.unclassified_safetensors_to_review.is_empty() {
        lines.push(format!("Unclassified Safetensors to review  {}  Check the paths below before relying on weight counts.",report.unclassified_safetensors_to_review.len()));
    }
    if report.same_repo_name {
        if report.hub_repo_id_changed == Some(true) || report.hub_created_at_changed == Some(true) {
            lines.push(
                "  Same name, conflicting Hub identity. Check for a replacement repository.".into(),
            );
        } else if report.hub_repo_id_changed.is_none() {
            lines.push("  Same name, Hub repository ID comparison unavailable.".into());
        }
    }
    lines.push(format!(
        "Shared weights  {} distinct SHA-256 values, {}",
        report.shared_weights.len(),
        human_pair(report.shared_weight_bytes)
    ));
    for (changed, label) in [
        (report.access_flags_changed, "Access flags"),
        (report.license_evidence_changed, "License evidence"),
        (report.base_changed, "Declared base"),
        (report.layout_changed, "Layout"),
        (report.tokenizer_directory_changed, "Tokenizer directory"),
    ] {
        if changed {
            lines.push(format!("  {label} changed"));
        }
    }
    match report.terms_files_changed {
        Some(true) => lines.push("  Terms files changed".into()),
        None => lines.push("  Terms file identity unknown".into()),
        Some(false) => {}
    }
    lines.push(format!(
        "Paths  {} unchanged, {} to review",
        report.unchanged,
        report.changes.len()
    ));
    let describe = |item: Option<&SourceFile>| match item {
        Some(file) => format!(
            "{} {} B {}",
            role_word(file.role),
            file.size_bytes,
            if file.required {
                "required"
            } else {
                "optional"
            }
        ),
        None => "-".into(),
    };
    for row in &report.changes {
        let label = match row.status {
            Status::Added => "added",
            Status::Absent => "absent",
            Status::Changed => "changed",
            Status::Unknown => "unknown",
            Status::MetadataChanged => "metadata changed",
        };
        lines.push(format!(
            "  {label}  {}  {} -> {}",
            row.path,
            describe(row.previous.as_ref()),
            describe(row.current.as_ref())
        ));
    }
    lines.push(report.guidance.into());
    lines.join("\n")
}
