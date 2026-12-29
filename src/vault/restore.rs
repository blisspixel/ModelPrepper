//! Offline replica, catalog rebuild, local-baseline import, and one-plan verification.
//! These paths do not open a socket, do not require a grant, and do not copy one.
use super::{Catalog, adoption, check_path, open_catalog, open_recovered_catalog, report, seal};
use crate::{Config, Error, Result, inventory::Source, plan::digest, validation::normalize_repo};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use super::seal::BUNDLE_NAME;

mod tools;
pub use tools::{ToolRestore, restore_tools, restore_tools_with_progress};

pub const PROVENANCE_LOCAL_BASELINE: &str = "local-baseline";
pub const PROVENANCE_UNRECORDED: &str = "sealed bundle (provenance unrecorded)";

/// Where a replica test stops. Neither point inserts a healthy replica row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplicaStop {
    BeforeRename,
    BeforeCatalog,
}

/// A verified second copy of one sealed revision. This is not a separate failure domain.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Replica {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub volume_label: String,
    pub path: PathBuf,
    pub file_count: usize,
    pub size_bytes: u64,
    pub failure_domain: &'static str,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

/// Custody and replica rows rebuilt from on-volume bundles. Approvals are not transferred.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Rebuild {
    pub schema_version: u32,
    pub status: &'static str,
    pub vault_id: String,
    pub custody_count: u64,
    pub replica_count: u64,
    pub damaged: Vec<String>,
    pub conflicts: Vec<String>,
    pub offline_volumes: Vec<String>,
    pub unbundled_directories: Vec<String>,
    pub unconfirmed_copies: Vec<String>,
    pub unknown_upstream_history: Vec<String>,
    pub approvals_transferred: bool,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

/// A copy recorded without upstream proof. Matching bytes do not relabel it.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BaselineImport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: &'static str,
    pub path: PathBuf,
    pub file_count: usize,
    pub size_bytes: u64,
    pub consistent_with: Option<String>,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct ManifestFile {
    path: String,
    sha256: String,
    size_bytes: u64,
}

pub(super) struct CustodyRow {
    pub(super) plan_id: String,
    pub(super) repo: String,
    pub(super) revision: String,
    pub(super) provenance: String,
    pub(super) volume_label: String,
    pub(super) relative: String,
    pub(super) manifest: String,
}

struct Found {
    bundle_id: String,
    repo: String,
    revision: String,
    provenance: String,
    volume_label: String,
    relative: String,
    manifest: String,
    files: Vec<ManifestFile>,
    protected: Option<super::protect::Sidecar>,
}

/// Count each recorded payload on a volume, including replicas. A retry can
/// replace its own missing payload without charging the same plan twice.
pub(super) fn volume_usage(
    catalog: &Catalog,
    label: &str,
    exclude_plan: Option<&str>,
) -> Result<u64> {
    let mut statement = catalog
        .db
        .prepare(
            "SELECT manifest FROM custody WHERE volume_label=?1 AND (?2 IS NULL OR plan_id<>?2)
         UNION ALL
         SELECT manifest FROM replicas WHERE volume_label=?1 AND (?2 IS NULL OR plan_id<>?2)",
        )
        .map_err(super::db)?;
    let rows = statement
        .query_map(rusqlite::params![label, exclude_plan], |row| {
            row.get::<_, String>(0)
        })
        .map_err(super::db)?;
    let mut total = 0u64;
    for row in rows {
        let size =
            crate::collection::measured_total(&row.map_err(super::db)?).ok_or_else(|| {
                Error::new(
                    "catalog_failed",
                    "a recorded copy cannot be measured against the storage limit",
                )
            })?;
        total = total.checked_add(size).ok_or_else(|| {
            Error::new("size_overflow", "stored payload total exceeds u64 capacity")
        })?;
    }
    Ok(total)
}

pub(super) fn check_volume_budget(
    catalog: &Catalog,
    config: &Config,
    label: &str,
    plan_id: &str,
    size: u64,
) -> Result<()> {
    let projected = volume_usage(catalog, label, Some(plan_id))?
        .checked_add(size)
        .ok_or_else(|| Error::new("size_overflow", "projected payload exceeds u64 capacity"))?;
    if projected > config.storage.max_stored_bytes {
        return Err(Error::new(
            "storage_ceiling_reached",
            "recorded copies on this volume plus this payload exceed storage.max_stored_bytes",
        ));
    }
    Ok(())
}

/// Identities shown when choosing a replica destination. Labels alone can be
/// reused after switching vaults or rebuilding a catalog.
#[derive(Clone, Copy, Debug)]
pub struct ReplicaExpectation<'a> {
    pub vault_id: &'a str,
    pub source_volume_id: &'a str,
    pub destination_volume_id: &'a str,
}

/// Copy one sealed revision onto another mounted volume and record it only after the hashes match.
pub fn replica(config: &Config, plan_id: &str, volume_label: &str) -> Result<Replica> {
    replica_with(config, plan_id, volume_label, None, None, |_, _| true)
}

/// Check the operator's confirmed vault and disks under the same writer lock
/// as the copy. A different source or destination requires a fresh confirmation.
pub fn replica_for(
    config: &Config,
    plan_id: &str,
    volume_label: &str,
    expected: ReplicaExpectation<'_>,
) -> Result<Replica> {
    replica_for_with_progress(config, plan_id, volume_label, expected, |_, _| true)
}

/// Report source and destination file checks. A stop is honored only before publication.
pub fn replica_for_with_progress(
    config: &Config,
    plan_id: &str,
    volume_label: &str,
    expected: ReplicaExpectation<'_>,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<Replica> {
    replica_with(
        config,
        plan_id,
        volume_label,
        Some(expected),
        None,
        progress,
    )
}

fn replica_with(
    config: &Config,
    plan_id: &str,
    volume_label: &str,
    expected: Option<ReplicaExpectation<'_>>,
    stop: Option<ReplicaStop>,
    mut progress: impl FnMut(u64, u64) -> bool,
) -> Result<Replica> {
    let catalog = open_catalog(config, false)?;
    let row = load_custody(&catalog, plan_id)?.ok_or_else(|| {
        Error::new(
            "revision_not_sealed",
            "replica requires a preserved revision in the catalog",
        )
    })?;
    if row.volume_label == volume_label {
        return Err(Error::new(
            "replica_same_volume",
            "a second folder on the sealing volume is not a replica",
        ));
    }
    let current = report(&catalog, config)?;
    let source_volume = mounted(&current, &row.volume_label)?;
    let destination = mounted(&current, volume_label)?;
    if let Some(expected) = expected
        && (expected.vault_id != current.vault_id
            || expected.source_volume_id != source_volume.volume_id
            || expected.destination_volume_id != destination.volume_id)
    {
        return Err(Error::new(
            "replica_changed",
            "The vault or disks changed. Reopen the library and confirm the copy again.",
        ));
    }
    let disks = CopyDisks {
        vault_id: &current.vault_id,
        source: Some(source_volume),
        destination,
    };
    disks.check()?;
    let source_root = fs::canonicalize(&source_volume.path).map_err(super::io)?;
    let dest_root = fs::canonicalize(&destination.path).map_err(super::io)?;
    check_path(&source_root)?;
    check_path(&dest_root)?;
    crate::filesystem::admit(&destination.path, crate::filesystem::Purpose::Payload)?;
    if !adoption::valid_relative_dir(&row.repo, &row.revision, &row.relative)
        || !safe_relative(&row.relative)
    {
        return Err(conflict());
    }
    let source = source_root.join(&row.relative);
    check_path(&source)?;
    let files = parse_manifest(&row.manifest)?;
    let total = files.len() as u64 * 2;
    let mut completed = 0;
    let mut checkpoint = || {
        if !progress(completed, total) {
            return Err(Error::new(
                "replica_cancelled",
                "Copy stopped before publication. The original and any staged files were kept. Choose the same backup disk to retry.",
            ));
        }
        completed += 1;
        Ok(())
    };
    checkpoint()?;
    let manifest_path = source.join(BUNDLE_NAME);
    let review = if row.provenance == adoption::PROVENANCE_LOCAL_UPSTREAM {
        match super::review::load(&catalog, config, &row.plan_id) {
            Ok(proposal) if proposal.review.volume_label == row.volume_label => Some(proposal),
            Ok(_) => None, // A rebuilt copy can live on a different volume from the original review.
            Err(error) if error.code == "proposal_not_found" => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let (bundle_bytes, verified_size) = if let Some(proposal) = review {
        let (bytes, size) =
            adoption_recovery_bundle(&proposal, &row, &source, &files, &mut checkpoint)?;
        match fs::symlink_metadata(&manifest_path) {
            Ok(_) => {
                let existing = seal::read_capped(&manifest_path, seal::BUNDLE_CAP)?;
                if !bundle_bytes_compatible(&existing, &bytes) {
                    return Err(conflict());
                }
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(super::io(error));
            }
            Err(_) => {}
        }
        (bytes, Some(size))
    } else {
        (seal::read_capped(&manifest_path, seal::BUNDLE_CAP)?, None)
    };
    let bundle = seal::parse_published_bundle(&bundle_bytes)?;
    check_bundle_identity(&bundle, &row, &files)?;
    let size = match verified_size {
        Some(size) => size,
        None => sweep_published_with(
            &source,
            &bundle.files,
            FilePurpose::Custody,
            &mut checkpoint,
        )?,
    };
    let published = dest_root.join(&row.relative);
    let staging = dest_root.join(".modelprepper-adopt").join(&row.plan_id);
    check_path(&published)?;
    check_path(&staging)?;
    disks.check()?;
    if directory_exists(&published)? {
        let existing_bytes = seal::read_capped(&published.join(BUNDLE_NAME), seal::BUNDLE_CAP)?;
        let existing_copy = seal::parse_published_bundle(&existing_bytes)?;
        if !bundle_bytes_compatible(&existing_bytes, &bundle_bytes) {
            return Err(conflict());
        }
        let sweep_files = if bundle.files.iter().any(|file| file.sha512.is_some()) {
            &bundle.files
        } else {
            &existing_copy.files
        };
        sweep_published_with(
            &published,
            sweep_files,
            FilePurpose::Custody,
            &mut checkpoint,
        )?;
        disks.check()?;
        record_replica(&catalog, &row, volume_label)?;
        if let Some(sidecar) = super::protect::load_sidecar_for(&catalog.db, plan_id)? {
            super::protect::write_sidecar(&published, &sidecar)?;
        }
        return Ok(replica_view(
            &row,
            volume_label,
            published,
            files.len(),
            size,
        ));
    }
    check_volume_budget(&catalog, config, volume_label, plan_id, size)?;
    seal::check_bundle_paths(files.iter().map(|file| file.path.as_str()))?;
    stage_payload_files(
        &source,
        &staging,
        &files,
        &bundle_bytes,
        &disks,
        config.storage.min_free_bytes,
        &mut checkpoint,
    )?;
    if stop == Some(ReplicaStop::BeforeRename) {
        return Err(Error::new(
            "replica_interrupted",
            "stopped before the replica was published",
        ));
    }
    disks.check()?;
    if let Some(parent) = published.parent() {
        super::create_dir_all_synced(&dest_root, parent)?;
    }
    fs::rename(&staging, &published).map_err(super::io)?;
    if let Some(parent) = staging.parent() {
        adoption::sync_dir(parent)?;
    }
    if let Some(parent) = published.parent() {
        adoption::sync_dir(parent)?;
    }
    sweep_published(&published, &bundle.files)?;
    if stop == Some(ReplicaStop::BeforeCatalog) {
        return Err(Error::new(
            "replica_interrupted",
            "stopped before the replica was recorded",
        ));
    }
    disks.check()?;
    record_replica(&catalog, &row, volume_label)?;
    if let Some(sidecar) = super::protect::load_sidecar_for(&catalog.db, plan_id)? {
        super::protect::write_sidecar(&published, &sidecar)?;
    }
    Ok(replica_view(
        &row,
        volume_label,
        published,
        files.len(),
        size,
    ))
}

/// Older and current local adoptions have a catalog manifest and a saved source review.
/// Build portable evidence only on the replica, using exactly the recorded custody files.
fn adoption_recovery_bundle(
    proposal: &super::review::Proposal,
    row: &CustodyRow,
    root: &Path,
    recorded: &[ManifestFile],
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<(Vec<u8>, u64)> {
    let inventory = &proposal.review.inventory;
    inventory.validate()?;
    if !inventory.complete
        || inventory.license.status != crate::inventory::EvidenceStatus::Matched
        || inventory.license.paths.is_empty()
        || inventory.source.repo_id != row.repo
        || inventory.source.resolved_revision != row.revision
    {
        return Err(conflict());
    }
    if inventory.license.paths.iter().any(|license| {
        !proposal
            .review
            .evidence
            .iter()
            .any(|item| &item.path == license)
    }) {
        return Err(conflict());
    }
    let mut files = Vec::with_capacity(recorded.len());
    let mut excluded = Vec::new();
    let mut total = 0_u64;
    for item in &inventory.files {
        // Older reviews may lack a selected list. Only an explicit exclusion
        // can exempt a required inventory file such as another GGUF quant.
        if proposal
            .review
            .excluded_files
            .binary_search(&item.path)
            .is_ok()
        {
            excluded.push(item.path.clone());
            continue;
        }
        let Ok(index) = recorded.binary_search_by(|file| file.path.cmp(&item.path)) else {
            if item.required {
                return Err(conflict());
            }
            excluded.push(item.path.clone());
            continue;
        };
        let expected = &recorded[index];
        if item.size_bytes != expected.size_bytes
            || item
                .path
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(BUNDLE_NAME))
        {
            return Err(conflict());
        }
        crate::verify::metadata_nofollow(root, &item.path)?;
        let (sha256, sha512) =
            adoption::matched_digests(&crate::verify::local_path(root, &item.path), item)?
                .filter(|(sha, _)| sha == &expected.sha256)
                .ok_or_else(|| {
                    Error::new("hash_mismatch", format!("{} hash_mismatch", item.path))
                })?;
        total = total
            .checked_add(item.size_bytes)
            .ok_or_else(|| Error::new("size_overflow", "replica size exceeds u64 capacity"))?;
        checkpoint()?;
        files.push(seal::BundleFile {
            path: item.path.clone(),
            size_bytes: item.size_bytes,
            sha256,
            sha512: Some(sha512),
            upstream_hash: item.upstream_hash.clone(),
        });
    }
    if files.len() != recorded.len()
        || proposal.review.evidence.iter().any(|evidence| {
            !files
                .iter()
                .any(|file| file.path == evidence.path && file.sha256 == evidence.sha256)
        })
    {
        return Err(conflict());
    }
    let kept = inventory
        .files
        .iter()
        .filter(|item| files.iter().any(|file| file.path == item.path))
        .cloned()
        .collect::<Vec<_>>();
    let bytes = seal::encode_verified_bundle(
        &row.plan_id,
        &inventory.source,
        &inventory.layout,
        &inventory.license.license_id,
        seal::BundleContents {
            files,
            excluded: &excluded,
            policy_paths: seal::policy_paths(&kept),
            tokenizer_directory: inventory.tokenizer_directory.clone(),
        },
        adoption::PROVENANCE_LOCAL_UPSTREAM,
    )?;
    Ok((bytes, total))
}

/// An offline, non-writing inspection of the configuration and mounted markers.
/// Payload verification takes place only after confirmation.
pub struct RecoveryPreview {
    catalog_path: PathBuf,
    volumes: Vec<crate::config::Volume>,
    markers: Vec<super::Identity>,
    config_digest: String,
}

impl RecoveryPreview {
    pub fn catalog_path(&self) -> &Path {
        &self.catalog_path
    }
    pub fn vault_id(&self) -> &str {
        &self.markers[0].vault_id
    }
    pub fn volumes_with_ids(&self) -> impl Iterator<Item = (&crate::config::Volume, &str)> {
        self.volumes
            .iter()
            .zip(self.markers.iter().map(|m| m.volume_id.as_str()))
    }
}

pub fn preview_recovery(config: &Config) -> Result<RecoveryPreview> {
    config.validate()?;
    super::validate_locations(config)?;
    if config
        .catalog_path
        .join("catalog.sqlite3")
        .try_exists()
        .map_err(super::io)?
    {
        return Err(Error::new(
            "catalog_exists",
            "A catalog already exists. Open the library instead. Recovery never replaces a database.",
        ));
    }
    super::only_entries(&config.catalog_path, &["writer.lock"])?;
    check_path(&config.catalog_path.join("writer.lock"))?;
    crate::filesystem::admit(&config.catalog_path, crate::filesystem::Purpose::Catalog)?;
    let markers = super::recovered_identities(config)?;
    if markers.is_empty() {
        return Err(Error::new(
            "volume_identity_missing",
            "Recovery needs a marked volume.",
        ));
    }
    for volume in &config.volumes {
        super::only_entries(
            &volume.path,
            &[
                super::MARKER,
                super::PENDING,
                "preserved",
                ".modelprepper-adopt",
            ],
        )?;
    }
    let bytes =
        serde_json::to_vec(config).map_err(|e| Error::new("invalid_config", e.to_string()))?;
    Ok(RecoveryPreview {
        catalog_path: config.catalog_path.clone(),
        volumes: config.volumes.clone(),
        markers,
        config_digest: digest(&bytes),
    })
}

/// Recheck the exact preview and require a fresh catalog even after acquiring the lock.
pub fn recover_missing(config: &Config, shown: &RecoveryPreview) -> Result<Rebuild> {
    recover_missing_with_progress(config, shown, |_, _| {})
}

/// Count inspected bundles on the current volume. Recovery cannot be cancelled mid-write.
pub fn recover_missing_with_progress(
    config: &Config,
    shown: &RecoveryPreview,
    mut progress: impl FnMut(u64, u64),
) -> Result<Rebuild> {
    let current = preview_recovery(config)?;
    if current.config_digest != shown.config_digest || current.markers != shown.markers {
        return Err(Error::new(
            "recovery_changed",
            "Vault settings or disks changed. Preview recovery again.",
        ));
    }
    let catalog = open_recovered_catalog(config, Some(&shown.markers))?;
    scan_bundles(config, catalog, &mut progress)
}

/// Read sealed bundles into a catalog. A missing database is rebuilt from volume markers.
/// Grants, proposals, and approval decisions are not created.
pub fn rebuild(config: &Config) -> Result<Rebuild> {
    let database = config.catalog_path.join("catalog.sqlite3");
    let catalog = if database.exists() {
        open_catalog(config, false)?
    } else {
        open_recovered_catalog(config, None)?
    };
    scan_bundles(config, catalog, &mut |_, _| {})
}

fn scan_bundles(
    config: &Config,
    catalog: Catalog,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Rebuild> {
    let current = report(&catalog, config)?;
    let mut found = Vec::new();
    let mut damaged = Vec::new();
    let mut offline_volumes = Vec::new();
    let mut unbundled_directories = Vec::new();
    for volume in &current.volumes {
        if volume.state != "mounted" {
            offline_volumes.push(volume.label.clone());
            continue;
        }
        let root = fs::canonicalize(&volume.path).map_err(super::io)?;
        check_path(&root)?;
        let preserved = root.join("preserved");
        match fs::symlink_metadata(&preserved) {
            Ok(meta) if meta.is_dir() && !linked(&meta) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => {
                damaged.push(format!("{}:preserved", volume.label));
                continue;
            }
        }
        let bundles = find_bundles(
            &preserved,
            &volume.label,
            &mut damaged,
            &mut unbundled_directories,
        );
        let total = bundles.len() as u64;
        progress(0, total);
        for (index, bundle_path) in bundles.into_iter().enumerate() {
            match inspect(&root, &volume.label, &bundle_path) {
                Ok(item) => found.push(item),
                Err(_) => damaged.push(format!("{}:{}", volume.label, bundle_path.display())),
            }
            progress(index as u64 + 1, total);
        }
    }
    // Hashing a large volume can span a mount change. Check all scanned
    // identities before adding the first custody or replica row.
    for volume in current.volumes.iter().filter(|v| v.state == "mounted") {
        volume.require_identity(&current.vault_id)?;
    }
    let mut unconfirmed: BTreeSet<_> = current
        .preserved
        .iter()
        .chain(&current.replicas)
        .filter(|copy| !offline_volumes.contains(&copy.volume_label))
        .map(|copy| (copy.volume_label.as_str(), copy.plan_id.as_str()))
        .collect();
    found.sort_by(|left, right| {
        (&left.bundle_id, &left.volume_label).cmp(&(&right.bundle_id, &right.volume_label))
    });
    let mut conflicts = Vec::new();
    let mut index = 0;
    while index < found.len() {
        let end = found[index..]
            .iter()
            .position(|item| item.bundle_id != found[index].bundle_id)
            .map(|offset| index + offset)
            .unwrap_or(found.len());
        let group = &found[index..end];
        if group.iter().any(|item| {
            item.repo != group[0].repo
                || item.revision != group[0].revision
                || item.provenance != group[0].provenance
                || item.manifest != group[0].manifest
                || item.relative != group[0].relative
        }) {
            conflicts.push(group[0].bundle_id.clone());
        } else if let Err(error) = record_found(&catalog, &config.storage.default_volume, group) {
            if error.code == "destination_conflict" {
                conflicts.push(group[0].bundle_id.clone());
            } else {
                return Err(error);
            }
        } else {
            for item in group {
                unconfirmed.remove(&(item.volume_label.as_str(), item.bundle_id.as_str()));
            }
        }
        index = end;
    }
    conflicts.sort();
    conflicts.dedup();
    damaged.sort();
    damaged.dedup();
    let custody_count = u64::try_from(count_rows(&catalog, "custody")?).unwrap_or(0);
    let replica_count = u64::try_from(count_rows(&catalog, "replicas")?).unwrap_or(0);
    unbundled_directories.sort();
    let complete = damaged.is_empty()
        && conflicts.is_empty()
        && offline_volumes.is_empty()
        && unbundled_directories.is_empty()
        && unconfirmed.is_empty();
    Ok(Rebuild {
        schema_version: 1,
        status: if complete { "rebuilt" } else { "partial" },
        vault_id: current.vault_id,
        custody_count,
        replica_count,
        damaged,
        conflicts,
        offline_volumes,
        unbundled_directories,
        unconfirmed_copies: unconfirmed
            .into_iter()
            .map(|(label, id)| format!("{label}:{id}"))
            .collect(),
        unknown_upstream_history: super::upstream::gaps(&catalog.db)?,
        approvals_transferred: false,
        transfer_authorized: false,
        workspace_bytes: None,
    })
}

/// A local tool kit is data. Keeping it gives no assurance about execution,
/// compatibility or publisher provenance.
#[derive(Debug, Clone, Serialize)]
pub struct ToolReceipt {
    pub preview: String,
    pub saved: bool,
    pub plan_id: String,
    pub repo_id: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub size_bytes: u64,
    pub files: Vec<String>,
    pub provenance: &'static str,
    pub transfer_authorized: bool,
}

/// With no confirmation, inspect the source and destination without copying.
/// Recompute the preview under the writer lock before publishing the same set.
pub fn keep_tools(
    config: &Config,
    source: &Path,
    name: &str,
    confirmation: Option<&str>,
) -> Result<ToolReceipt> {
    keep_tools_with_progress(config, source, name, confirmation, |_, _| {})
}

/// Report source files checked and, after confirmation, destination files prepared.
pub fn keep_tools_with_progress(
    config: &Config,
    source: &Path,
    name: &str,
    confirmation: Option<&str>,
    mut progress: impl FnMut(u64, u64),
) -> Result<ToolReceipt> {
    let repo = tool_repo(name)?;
    let prepared = prepare_baseline(
        config,
        source,
        repo,
        BaselineKind::Tools,
        &config.storage.default_volume,
        &mut |done, total| {
            progress(
                done,
                if confirmation.is_some() {
                    total * 2
                } else {
                    total
                },
            )
        },
    )?;
    let n = prepared.files.len() as u64;
    let mut done = n;
    tool_receipt(config, prepared, confirmation, &mut || {
        done += 1;
        progress(done, n * 2);
        Ok(())
    })
}

fn tool_repo(name: &str) -> Result<String> {
    let repo = format!("local-tools/{name}");
    if !name
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || normalize_repo(&repo).as_deref().ok() != Some(repo.as_str())
        || crate::validation::validate_file_path(name).is_err()
    {
        return Err(Error::new(
            "invalid_tool_name",
            "Choose a portable name of up to 96 ASCII characters. Start with a letter or digit and use only letters, digits, dots, hyphens and underscores.",
        ));
    }
    Ok(repo)
}

fn tool_revision(files: &[ManifestFile]) -> Result<String> {
    let identity = serde_json::to_vec(&("modelprepper.tools.v1", files))
        .map_err(|error| Error::new("output_failed", error.to_string()))?;
    Ok(digest(&identity)[..40].to_owned())
}

fn tool_receipt(
    config: &Config,
    prepared: PreparedBaseline,
    confirmation: Option<&str>,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<ToolReceipt> {
    let preview = digest(
        &serde_json::to_vec(&(
            "modelprepper.keep-tools.v1",
            &prepared.plan_id,
            &prepared.source,
            &prepared.published,
            &prepared.vault_id,
            &prepared.volume.volume_id,
            &config.catalog_path,
            digest(&config.canonical_bytes()?),
        ))
        .map_err(|error| Error::new("output_failed", error.to_string()))?,
    );
    if confirmation.is_some_and(|token| token != preview) {
        return Err(Error::new(
            "tool_preview_changed",
            "The tool folder, vault or policy changed. Review the tool files again.",
        ));
    }
    let receipt = ToolReceipt {
        preview,
        saved: confirmation.is_some(),
        plan_id: prepared.plan_id.clone(),
        repo_id: prepared.repo.clone(),
        source: prepared.source.clone(),
        destination: prepared.published.clone(),
        size_bytes: prepared.size,
        files: prepared.files.iter().map(|f| f.path.clone()).collect(),
        provenance: PROVENANCE_LOCAL_BASELINE,
        transfer_authorized: false,
    };
    if confirmation.is_some() {
        publish_baseline(config, prepared, checkpoint)?;
    } else if !directory_exists(&prepared.published)? {
        check_volume_budget(
            &prepared.catalog,
            config,
            &prepared.volume.label,
            &prepared.plan_id,
            prepared.size,
        )?;
    }
    Ok(receipt)
}

enum BaselineKind<'a> {
    Import(&'a str),
    Tools,
}

struct PreparedBaseline {
    catalog: Catalog,
    vault_id: String,
    volume: super::VolumeStatus,
    source: PathBuf,
    repo: String,
    revision: String,
    plan_id: String,
    published: PathBuf,
    staging: PathBuf,
    files: Vec<ManifestFile>,
    sha512s: BTreeMap<String, String>,
    size: u64,
}

/// Copy a local folder and record it as a baseline. Upstream proof is not invented.
pub fn import_baseline(
    config: &Config,
    source: &Path,
    repo: &str,
    revision: &str,
    volume_label: &str,
) -> Result<BaselineImport> {
    let repo = normalize_repo(repo)?;
    if revision.len() != 40
        || !revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::new(
            "invalid_revision",
            "a local-baseline revision is a 40-hex label, not an upstream pin",
        ));
    }
    let prepared = prepare_baseline(
        config,
        source,
        repo,
        BaselineKind::Import(revision),
        volume_label,
        &mut |_, _| {},
    )?;
    publish_baseline(config, prepared, &mut || Ok(()))
}

fn prepare_baseline(
    config: &Config,
    source: &Path,
    repo: String,
    kind: BaselineKind<'_>,
    volume_label: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<PreparedBaseline> {
    let catalog = open_catalog(config, false)?;
    let owner = super::identities(&catalog, config)?;
    let (identity, path) = owner
        .volumes
        .into_iter()
        .find(|(id, _)| id.label == volume_label)
        .ok_or_else(|| Error::new("unknown_volume", "the named volume is not in this vault"))?;
    let volume = super::volume_status(identity, path)?;
    if volume.state != "mounted" {
        return Err(Error::new(
            "volume_unavailable",
            "connect the configured destination disk with its original identity",
        ));
    }
    crate::filesystem::admit(&volume.path, crate::filesystem::Purpose::Payload)?;
    let source = adoption::checked_source(config, source)?;
    let tools = matches!(kind, BaselineKind::Tools);
    if tools
        && (source.file_name().is_none()
            || crate::config::paths_overlap(&source, &config.stage_dir()))
    {
        return Err(Error::new(
            "unsafe_tool_source",
            "Choose a dedicated folder outside the downloads directory.",
        ));
    }
    let names = collect_payload(&source, tools, 1024)?;
    if names.is_empty() {
        return Err(Error::new(
            "empty_revision",
            "a local baseline needs at least one file",
        ));
    }
    seal::check_bundle_paths(names.iter().map(String::as_str))?;
    let mut files = Vec::with_capacity(names.len());
    let mut sha512s = BTreeMap::new();
    let count = names.len() as u64;
    progress(0, count);
    for name in names {
        let meta = match crate::verify::metadata_nofollow(&source, &name)? {
            Some(meta) => meta,
            None => {
                return Err(Error::new(
                    "unsafe_path",
                    "a local baseline contains a non-regular file",
                ));
            }
        };
        if !meta.is_file() {
            return Err(Error::new(
                "unsafe_path",
                "a local baseline contains a non-regular file",
            ));
        }
        let path = crate::verify::local_path(&source, &name);
        let purpose = if tools {
            FilePurpose::Tool
        } else {
            FilePurpose::Custody
        };
        let hashed = purpose.hash(&path, meta.len(), &name)?;
        progress(files.len() as u64 + 1, count);
        sha512s.insert(name.clone(), hashed.sha512);
        files.push(ManifestFile {
            path: name,
            sha256: hashed.sha256,
            size_bytes: meta.len(),
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let revision = match kind {
        BaselineKind::Import(revision) => revision.to_owned(),
        BaselineKind::Tools => tool_revision(&files)?,
    };
    let plan_id = baseline_id(&repo, &revision, &files)?;
    let size = files
        .iter()
        .try_fold(0_u64, |total, file| total.checked_add(file.size_bytes))
        .ok_or_else(|| Error::new("size_overflow", "baseline size exceeds u64 capacity"))?;
    volume.require_identity(&owner.vault_id)?;
    let root = fs::canonicalize(&volume.path).map_err(super::io)?;
    check_path(&root)?;
    let published = adoption::publish_dir(&root, &repo, &revision);
    let staging = root.join(".modelprepper-adopt").join(&plan_id);
    check_path(&published)?;
    check_path(&staging)?;
    Ok(PreparedBaseline {
        catalog,
        vault_id: owner.vault_id,
        volume,
        source,
        repo,
        revision,
        plan_id,
        published,
        staging,
        files,
        sha512s,
        size,
    })
}

fn publish_baseline(
    config: &Config,
    prepared: PreparedBaseline,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<BaselineImport> {
    let PreparedBaseline {
        catalog,
        vault_id,
        volume,
        source,
        repo,
        revision,
        plan_id,
        published,
        staging,
        files,
        sha512s,
        size,
    } = prepared;
    let volume_label = volume.label.as_str();
    let revision = revision.as_str();
    let consistent_with = consistent_plan(&catalog, &plan_id, &files)?;
    if directory_exists(&published)? {
        sweep_with(&published, &files, checkpoint)?;
        let bundle = seal::read_published_bundle(&published.join(BUNDLE_NAME))?;
        if bundle.bundle_id != plan_id
            || bundle.repo_id != repo
            || bundle.resolved_revision != revision
            || bundle.provenance != PROVENANCE_LOCAL_BASELINE
            || !same_files(&bundle.files, &files)
        {
            return Err(conflict());
        }
        volume.require_identity(&vault_id)?;
        record_baseline(&catalog, &plan_id, &repo, revision, volume_label, &files)?;
        return Ok(baseline_view(
            plan_id,
            repo,
            revision,
            published,
            files.len(),
            size,
            consistent_with,
        ));
    }
    check_volume_budget(&catalog, config, volume_label, &plan_id, size)?;
    let bundle = baseline_bundle(&plan_id, &repo, revision, &files, &sha512s)?;
    stage_payload_files(
        &source,
        &staging,
        &files,
        &bundle,
        &CopyDisks {
            vault_id: &vault_id,
            source: None,
            destination: &volume,
        },
        config.storage.min_free_bytes,
        checkpoint,
    )?;
    volume.require_identity(&vault_id)?;
    let volume_root = fs::canonicalize(&volume.path).map_err(super::io)?;
    if let Some(parent) = published.parent() {
        super::create_dir_all_synced(&volume_root, parent)?;
    }
    fs::rename(&staging, &published).map_err(super::io)?;
    if let Some(parent) = staging.parent() {
        adoption::sync_dir(parent)?;
    }
    if let Some(parent) = published.parent() {
        adoption::sync_dir(parent)?;
    }
    sweep(&published, &files)?;
    volume.require_identity(&vault_id)?;
    record_baseline(&catalog, &plan_id, &repo, revision, volume_label, &files)?;
    Ok(baseline_view(
        plan_id,
        repo,
        revision,
        published,
        files.len(),
        size,
        consistent_with,
    ))
}

fn record_found(catalog: &Catalog, default_volume: &str, group: &[Found]) -> Result<()> {
    // All rows for one bundle commit together, including when a later replica conflicts.
    let tx = catalog.db.unchecked_transaction().map_err(super::db)?;
    let existing = load_custody(catalog, &group[0].bundle_id)?;
    let primary = if let Some(row) = existing {
        if row.repo != group[0].repo
            || row.revision != group[0].revision
            || (group[0].provenance != PROVENANCE_UNRECORDED
                && row.provenance != group[0].provenance)
            || parse_manifest(&row.manifest)? != group[0].files
        {
            return Err(conflict());
        }
        row.volume_label
    } else {
        // The configured default volume stays the custody location when it still
        // holds a matching bundle. Otherwise the first label wins. Both copies stay sealed.
        let chosen = group
            .iter()
            .find(|item| item.volume_label == default_volume)
            .unwrap_or(&group[0]);
        adoption::record_custody(
            catalog,
            &adoption::CustodyRecord {
                plan_id: &chosen.bundle_id,
                repo: &chosen.repo,
                revision: &chosen.revision,
                provenance: &chosen.provenance,
                volume_label: &chosen.volume_label,
                relative: &chosen.relative,
                manifest: &chosen.manifest,
            },
        )?;
        super::upstream::mark_gap(&tx, &chosen.repo)?;
        chosen.volume_label.clone()
    };
    for item in group {
        if item.volume_label == primary {
            continue;
        }
        insert_replica(
            catalog,
            &item.bundle_id,
            &item.volume_label,
            &item.relative,
            &item.manifest,
        )?;
    }
    if let Some(sidecar) = group
        .iter()
        .find(|item| item.volume_label == default_volume)
        .and_then(|item| item.protected.as_ref())
        .or_else(|| group.iter().find_map(|item| item.protected.as_ref()))
    {
        super::protect::restore_record(&tx, sidecar)?;
    }
    tx.commit().map_err(super::db)
}

fn record_replica(catalog: &Catalog, row: &CustodyRow, volume_label: &str) -> Result<()> {
    insert_replica(
        catalog,
        &row.plan_id,
        volume_label,
        &row.relative,
        &row.manifest,
    )
}

fn record_baseline(
    catalog: &Catalog,
    plan_id: &str,
    repo: &str,
    revision: &str,
    volume_label: &str,
    files: &[ManifestFile],
) -> Result<()> {
    let manifest = manifest_json(files)?;
    match load_custody(catalog, plan_id)? {
        Some(row)
            if row.provenance != PROVENANCE_LOCAL_BASELINE
                || row.repo != repo
                || row.revision != revision
                || row.relative != adoption::relative_dir(repo, revision)
                || parse_manifest(&row.manifest)? != files =>
        {
            Err(conflict())
        }
        Some(row) if row.volume_label != volume_label => {
            record_replica(catalog, &row, volume_label)
        }
        Some(_) => Ok(()),
        None => adoption::record_custody(
            catalog,
            &adoption::CustodyRecord {
                plan_id,
                repo,
                revision,
                provenance: PROVENANCE_LOCAL_BASELINE,
                volume_label,
                relative: &adoption::relative_dir(repo, revision),
                manifest: &manifest,
            },
        ),
    }
}

fn insert_replica(
    catalog: &super::Catalog,
    plan_id: &str,
    volume_label: &str,
    relative: &str,
    manifest: &str,
) -> Result<()> {
    let stored: Option<(String, String)> = catalog
        .db
        .query_row(
            "SELECT relative_dir, manifest FROM replicas WHERE plan_id = ?1 AND volume_label = ?2",
            rusqlite::params![plan_id, volume_label],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(super::db)?;
    match stored {
        Some((path, existing)) if path != relative || existing != manifest => Err(conflict()),
        Some(_) => Ok(()),
        None => {
            catalog
                .db
                .execute(
                    "INSERT INTO replicas (plan_id, volume_label, relative_dir, manifest) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![plan_id, volume_label, relative, manifest],
                )
                .map_err(super::db)?;
            Ok(())
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SealedVerification {
    /// For a local follow-up inspection only. Do not export private paths.
    #[serde(skip)]
    pub bundle_path: Option<PathBuf>,
    pub provenance: String,
    pub verified_payload_bytes: Option<u64>,
    /// Physical filesystem allocation in bytes on Unix (`blocks * 512`).
    /// May differ from logical payload bytes on sparse, compressed, or CoW volumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocated_bytes: Option<u64>,
    pub target_free_bytes: Option<u64>,
    pub storage_fit: &'static str,
    pub memory_fit: &'static str,
    pub readiness_profile: &'static str,
    pub offline_task: &'static str,
    pub schema_version: u32,
    pub action: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub volume_label: String,
    pub volume_state: &'static str,
    pub copy_kind: &'static str,
    /// True only when every sealed file matches. An empty manifest is not a match.
    pub matched: bool,
    pub files: Vec<SealedFile>,
    pub network_contact: bool,
    pub transfer_authorized: bool,
    pub vault_mutated: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SealedFile {
    pub size_bytes: u64,
    pub path: String,
    pub status: &'static str,
}

impl SealedVerification {
    /// Compare only freshly verified payload with a caller-supplied allowance.
    pub fn compare_storage(&mut self, free: u64) {
        self.target_free_bytes = Some(free);
        self.storage_fit = match self.verified_payload_bytes {
            None => "unknown",
            Some(bytes) if bytes <= free => "fits",
            Some(_) => "too_large",
        };
    }
}

/// Hash one sealed plan with the existing file hash. Other plans are not read.
pub fn verify_sealed(config: &Config, plan_id: &str) -> Result<SealedVerification> {
    verify_sealed_on_volume(config, plan_id, None)
}

/// Hash just the selected catalog location, including when another disk is offline.
pub fn verify_sealed_on_volume(
    config: &Config,
    plan_id: &str,
    selected_volume: Option<&str>,
) -> Result<SealedVerification> {
    verify_sealed_with_progress(config, plan_id, selected_volume, |_, _| true)
}

/// Report completed files, including damaged entries. Cancellation yields no receipt.
pub fn verify_sealed_with_progress(
    config: &Config,
    plan_id: &str,
    selected_volume: Option<&str>,
    mut progress: impl FnMut(u64, u64) -> bool,
) -> Result<SealedVerification> {
    if plan_id.len() != 64
        || !plan_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::new(
            "invalid_plan",
            "a plan id is 64 lowercase hex characters",
        ));
    }
    let catalog = open_catalog(config, false)?;
    let Some(row) = load_custody(&catalog, plan_id)? else {
        return Err(Error::new("plan_not_stored", "that plan is not in custody"));
    };
    let label = selected_volume.unwrap_or(&row.volume_label);
    let ownership = super::identities(&catalog, config)?;
    let (identity, path) = ownership
        .volumes
        .into_iter()
        .find(|(identity, _)| identity.label == label)
        .ok_or_else(|| Error::new("unknown_volume", "the named volume is not in this vault"))?;
    let is_replica = label != row.volume_label;
    let kind = if is_replica { "replica" } else { "custody" };
    if normalize_repo(&row.repo).as_deref().ok() != Some(row.repo.as_str())
        || crate::validation::validate_hex(&row.revision, 40).is_err()
    {
        return Err(conflict());
    }
    if !safe_relative(&row.relative) {
        return Err(conflict());
    }
    let expected_relative = if adoption::valid_relative_dir(&row.repo, &row.revision, &row.relative)
    {
        row.relative.clone()
    } else {
        adoption::relative_dir(&row.repo, &row.revision)
    };
    let files = parse_manifest(&row.manifest)?;
    if is_replica {
        let (relative, manifest): (String, String) = catalog
            .db
            .query_row(
                "SELECT relative_dir, manifest FROM replicas WHERE plan_id=?1 AND volume_label=?2",
                rusqlite::params![plan_id, label],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(super::db)?
            .ok_or_else(|| {
                Error::new(
                    "replica_not_recorded",
                    "this plan has no recorded replica on that volume",
                )
            })?;
        if relative != expected_relative || parse_manifest(&manifest)? != files {
            return Err(conflict());
        }
    }
    let volume = super::volume_status(identity, path)?;
    drop(catalog);
    if volume.state != "mounted" {
        return Ok(sealed_report(
            &row,
            &volume,
            kind,
            "offline",
            false,
            Vec::new(),
        ));
    }
    let root = fs::canonicalize(&volume.path).map_err(super::io)?;
    let directory = root.join(expected_relative);
    check_path(&directory)?;
    let bundle_path = directory.join(BUNDLE_NAME);
    let has_bundle = match fs::symlink_metadata(&bundle_path) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(super::io(error)),
    };
    let bundle_sha512: BTreeMap<String, String> = if is_replica || has_bundle {
        let bundle = seal::read_published_bundle(&bundle_path)?;
        check_bundle_identity(&bundle, &row, &files)?;
        bundle
            .files
            .into_iter()
            .filter_map(|file| file.sha512.map(|sha512| (file.path, sha512)))
            .collect()
    } else {
        BTreeMap::new()
    };
    let mut checked = Vec::with_capacity(files.len());
    let mut matched = !files.is_empty();
    let mut checkpoint = |done: usize| {
        if progress(done as u64, files.len() as u64) {
            Ok(())
        } else {
            Err(Error::new(
                "verification_cancelled",
                "Verification stopped. Saved files were kept. Choose Verify again to restart the check.",
            ))
        }
    };
    checkpoint(0)?;
    for file in &files {
        let status = sealed_status(
            &directory,
            file,
            bundle_sha512.get(&file.path).map(String::as_str),
        );
        if status != "match" {
            matched = false;
        }
        checked.push(SealedFile {
            size_bytes: file.size_bytes,
            path: file.path.clone(),
            status,
        });
        checkpoint(checked.len())?;
    }
    volume.require_identity(&ownership.vault_id)?;
    if !config.inspect_only
        && let Ok(now) = super::watch::unix_now()
        && let Ok(catalog) = open_catalog(config, false)
    {
        let _ = super::scrub::record_verification(
            &catalog,
            kind,
            plan_id,
            label,
            if matched { "verified" } else { "damaged" },
            if matched {
                "all bundle digests matched"
            } else {
                "one or more files failed verification"
            },
            now,
        );
    }
    let mut result = sealed_report(&row, &volume, kind, "verified", matched, checked);
    if matched {
        result.allocated_bytes = sum_allocated_bytes(&directory, &files);
        if has_bundle {
            result.bundle_path = Some(directory);
        }
    }
    Ok(result)
}

#[cfg(unix)]
fn sum_allocated_bytes(directory: &Path, files: &[ManifestFile]) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mut total = 0u64;
    for file in files {
        let meta = fs::symlink_metadata(crate::verify::local_path(directory, &file.path)).ok()?;
        if !meta.is_file() {
            return None;
        }
        total = total.checked_add(meta.blocks().saturating_mul(512))?;
    }
    Some(total)
}

#[cfg(not(unix))]
fn sum_allocated_bytes(_directory: &Path, _files: &[ManifestFile]) -> Option<u64> {
    None
}

fn check_bundle_identity(
    bundle: &seal::PublishedBundle,
    row: &CustodyRow,
    files: &[ManifestFile],
) -> Result<()> {
    if bundle.bundle_id != row.plan_id
        || bundle.repo_id != row.repo
        || bundle.resolved_revision != row.revision
        || (bundle.provenance != row.provenance
            && (!bundle.provenance.is_empty()
                || row.provenance == adoption::PROVENANCE_LOCAL_UPSTREAM))
        || !same_files(&bundle.files, files)
    {
        return Err(conflict());
    }
    Ok(())
}

fn sealed_report(
    row: &CustodyRow,
    volume: &super::VolumeStatus,
    copy_kind: &'static str,
    action: &'static str,
    matched: bool,
    files: Vec<SealedFile>,
) -> SealedVerification {
    let verified_payload_bytes = if matched {
        files
            .iter()
            .try_fold(0_u64, |sum, file| sum.checked_add(file.size_bytes))
    } else {
        None
    };
    let gguf = files.iter().any(|f| crate::readiness::is_gguf(&f.path));
    SealedVerification {
        bundle_path: None,
        provenance: row.provenance.clone(),
        verified_payload_bytes,
        allocated_bytes: None,
        target_free_bytes: None,
        storage_fit: "unknown",
        memory_fit: "unknown",
        readiness_profile: if gguf {
            "unsupported_gguf"
        } else {
            "not_checked"
        },
        offline_task: "untested",
        schema_version: 1,
        action,
        volume_label: volume.label.clone(),
        volume_state: volume.state,
        copy_kind,
        plan_id: row.plan_id.clone(),
        repo_id: row.repo.clone(),
        resolved_revision: row.revision.clone(),
        matched,
        files,
        network_contact: false,
        transfer_authorized: false,
        vault_mutated: false,
        downloads_started: false,
        workspace_bytes: None,
    }
}

fn bundle_bytes_compatible(existing: &[u8], expected: &[u8]) -> bool {
    if existing == expected {
        return true;
    }
    let (Ok(mut left), Ok(mut right)) = (
        serde_json::from_slice::<serde_json::Value>(existing),
        serde_json::from_slice::<serde_json::Value>(expected),
    ) else {
        return false;
    };
    if let (Some(left_files), Some(right_files)) = (
        left.get_mut("files").and_then(|v| v.as_array_mut()),
        right.get_mut("files").and_then(|v| v.as_array_mut()),
    ) && left_files.len() == right_files.len()
    {
        for (a, b) in left_files.iter_mut().zip(right_files.iter_mut()) {
            if let (Some(a_obj), Some(b_obj)) = (a.as_object_mut(), b.as_object_mut())
                && (!a_obj.contains_key("sha512") || !b_obj.contains_key("sha512"))
            {
                a_obj.remove("sha512");
                b_obj.remove("sha512");
            }
        }
    }
    left == right
}

fn sealed_status(
    directory: &Path,
    file: &ManifestFile,
    expected_sha512: Option<&str>,
) -> &'static str {
    if crate::validation::validate_file_path(&file.path).is_err() {
        return "mismatch";
    }
    let path = crate::verify::local_path(directory, &file.path);
    match hash_file_digests(
        directory,
        &file.path,
        file.size_bytes,
        &file.sha256,
        expected_sha512,
        FilePurpose::Custody,
    ) {
        Ok(()) => "match",
        Err(error) if error.code == "hash_mismatch" && fs::symlink_metadata(&path).is_err() => {
            "missing"
        }
        Err(error) if error.code == "hash_mismatch" || error.code == "unsafe_path" => "mismatch",
        Err(_) => "unreadable",
    }
}

pub(super) fn is_tool_kit(row: &CustodyRow) -> Result<bool> {
    let Some(name) = row.repo.strip_prefix("local-tools/") else {
        return Ok(false);
    };
    let files = parse_manifest(&row.manifest)?;
    Ok(row.provenance == PROVENANCE_LOCAL_BASELINE
        && tool_repo(name).ok().as_deref() == Some(row.repo.as_str())
        && row.revision == tool_revision(&files)?
        && row.relative == adoption::relative_dir(&row.repo, &row.revision)
        && baseline_id(&row.repo, &row.revision, &files)? == row.plan_id
        && !files.is_empty()
        && files.len() <= 1024
        && !files.iter().any(|file| {
            file.path
                .split('/')
                .any(|s| s.starts_with('.') || s.eq_ignore_ascii_case(BUNDLE_NAME))
        }))
}

pub(super) fn load_custody(catalog: &super::Catalog, plan_id: &str) -> Result<Option<CustodyRow>> {
    match catalog.db.query_row(
        "SELECT plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest FROM custody WHERE plan_id = ?1",
        [plan_id],
        |row| {
            Ok(CustodyRow {
                plan_id: row.get(0)?,
                repo: row.get(1)?,
                revision: row.get(2)?,
                provenance: row.get(3)?,
                volume_label: row.get(4)?,
                relative: row.get(5)?,
                manifest: row.get(6)?,
            })
        },
    ) {
        Ok(row) => Ok(Some(row)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(super::db(error)),
    }
}

fn inspect(root: &Path, label: &str, bundle_path: &Path) -> Result<Found> {
    let bundle = seal::read_published_bundle(bundle_path)?;
    let directory = bundle_path
        .parent()
        .ok_or_else(|| Error::new("not_sealed", "the bundle manifest is missing or unreadable"))?;
    let legacy_dir = adoption::publish_dir(root, &bundle.repo_id, &bundle.resolved_revision);
    let paths: Vec<&str> = bundle.files.iter().map(|file| file.path.as_str()).collect();
    let selection = adoption::selection_id(&bundle.profile, &paths);
    let selection_dir = adoption::selection_publish_dir(
        root,
        &bundle.repo_id,
        &bundle.resolved_revision,
        &selection,
    );
    let relative = if normalize_repo(&bundle.repo_id).as_deref().ok()
        == Some(bundle.repo_id.as_str())
        && directory == legacy_dir
    {
        adoption::relative_dir(&bundle.repo_id, &bundle.resolved_revision)
    } else if normalize_repo(&bundle.repo_id).as_deref().ok() == Some(bundle.repo_id.as_str())
        && directory == selection_dir
    {
        adoption::selection_relative_dir(&bundle.repo_id, &bundle.resolved_revision, &selection)
    } else {
        return Err(Error::new(
            "not_sealed",
            "a bundle outside its revision directory is not a seal",
        ));
    };
    let files = bundle
        .files
        .iter()
        .map(|file| ManifestFile {
            path: file.path.clone(),
            sha256: file.sha256.clone(),
            size_bytes: file.size_bytes,
        })
        .collect::<Vec<_>>();
    if bundle.provenance == PROVENANCE_LOCAL_BASELINE
        && baseline_id(&bundle.repo_id, &bundle.resolved_revision, &files)? != bundle.bundle_id
    {
        return Err(conflict());
    }
    sweep_published(directory, &bundle.files)?;
    let provenance = if bundle.provenance.is_empty() {
        PROVENANCE_UNRECORDED.into()
    } else {
        bundle.provenance
    };
    let protected = super::protect::read_sidecar(directory, &bundle.bundle_id)?;
    Ok(Found {
        bundle_id: bundle.bundle_id,
        repo: bundle.repo_id,
        revision: bundle.resolved_revision,
        provenance,
        volume_label: label.into(),
        relative,
        manifest: manifest_json(&files)?,
        files,
        protected,
    })
}

fn find_bundles(
    preserved: &Path,
    label: &str,
    damaged: &mut Vec<String>,
    unbundled: &mut Vec<String>,
) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![(preserved.to_path_buf(), false)];
    while let Some((dir, inside_payload)) = stack.pop() {
        let mut entries = Vec::new();
        let Ok(children) = fs::read_dir(&dir) else {
            damaged.push(format!("{label}:{}", dir.display()));
            continue;
        };
        let mut fully_listed = true;
        for entry in children {
            match entry {
                Ok(entry) => entries.push(entry.path()),
                Err(_) => fully_listed = false,
            }
        }
        if !fully_listed {
            damaged.push(format!("{label}:{}", dir.display()));
        }
        entries.sort();
        // Keep revision directories visible when their rebuild document is
        // absent. Plain local adoptions can legitimately have this shape.
        let revision_root = dir.parent().and_then(Path::parent).and_then(Path::parent)
            == Some(preserved)
            && dir
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|v| crate::validation::validate_hex(v, 40).is_ok());
        let has_direct_bundle = entries.binary_search(&dir.join(BUNDLE_NAME)).is_ok();
        let has_selection_bundle = revision_root
            && entries.iter().any(|entry| {
                entry
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| crate::validation::validate_hex(name, 16).is_ok())
                    && fs::symlink_metadata(entry).is_ok_and(|meta| !linked(&meta) && meta.is_dir())
                    && fs::symlink_metadata(entry.join(BUNDLE_NAME))
                        .is_ok_and(|meta| !linked(&meta) && meta.is_file())
            });
        if revision_root && fully_listed && !has_direct_bundle && !has_selection_bundle {
            unbundled.push(format!("{label}:{}", dir.display()));
        }
        let selection_root = !inside_payload
            && !revision_root
            && dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .and_then(Path::parent)
                == Some(preserved)
            && dir
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|v| v.to_str())
                .is_some_and(|v| crate::validation::validate_hex(v, 40).is_ok())
            && dir
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|v| crate::validation::validate_hex(v, 16).is_ok());
        if selection_root && fully_listed && !has_direct_bundle {
            unbundled.push(format!("{label}:{}", dir.display()));
        }
        for path in entries {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                damaged.push(format!("{label}:{}", path.display()));
                continue;
            };
            if linked(&meta) {
                damaged.push(format!("{label}:{}", path.display()));
                continue;
            }
            let bundle_name = path.file_name().and_then(|name| name.to_str()) == Some(BUNDLE_NAME);
            let is_hex16_dir = revision_root
                && meta.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| crate::validation::validate_hex(name, 16).is_ok());
            let is_selection_child = is_hex16_dir
                && (!has_direct_bundle
                    || fs::symlink_metadata(path.join(BUNDLE_NAME))
                        .is_ok_and(|bundle_meta| !linked(&bundle_meta) && bundle_meta.is_file()));
            // Revision roots and per-selection roots reserve `modelprepper-bundle.json`.
            if meta.is_dir() && !((revision_root || selection_root) && bundle_name) {
                let child_inside_payload =
                    inside_payload || selection_root || (revision_root && !is_selection_child);
                stack.push((path, child_inside_payload));
            } else if !inside_payload && bundle_name {
                if meta.is_file() {
                    found.push(path);
                } else {
                    damaged.push(format!("{label}:{}", path.display()));
                }
            }
        }
    }
    found
}

fn sweep(root: &Path, files: &[ManifestFile]) -> Result<u64> {
    sweep_with(root, files, &mut || Ok(()))
}
fn sweep_with(
    root: &Path,
    files: &[ManifestFile],
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<u64> {
    let mut total = 0_u64;
    for file in files {
        hash_file(root, file)?;
        checkpoint()?;
        total = total
            .checked_add(file.size_bytes)
            .ok_or_else(|| Error::new("size_overflow", "sealed size exceeds u64 capacity"))?;
    }
    Ok(total)
}

fn sweep_published(root: &Path, files: &[seal::PublishedFile]) -> Result<u64> {
    sweep_published_with(root, files, FilePurpose::Custody, &mut || Ok(()))
}

#[derive(Clone, Copy)]
enum FilePurpose {
    Custody,
    Tool,
}

impl FilePurpose {
    fn hash(self, path: &Path, size: u64, name: &str) -> Result<crate::integrity::StreamedHash> {
        let input = File::open(path).map_err(super::io)?;
        match self {
            Self::Custody => crate::integrity::hash_exact(
                input,
                size,
                crate::inventory::HashAlgorithm::Sha256,
                |_| {},
            ),
            Self::Tool => crate::integrity::hash_retained_payload(input, size, name),
        }
    }
}

fn sweep_published_with(
    root: &Path,
    files: &[seal::PublishedFile],
    purpose: FilePurpose,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<u64> {
    let mut total = 0_u64;
    for file in files {
        hash_file_digests(
            root,
            &file.path,
            file.size_bytes,
            &file.sha256,
            file.sha512.as_deref(),
            purpose,
        )?;
        checkpoint()?;
        total = total
            .checked_add(file.size_bytes)
            .ok_or_else(|| Error::new("size_overflow", "sealed size exceeds u64 capacity"))?;
    }
    Ok(total)
}

fn hash_file(root: &Path, file: &ManifestFile) -> Result<()> {
    hash_file_digests(
        root,
        &file.path,
        file.size_bytes,
        &file.sha256,
        None,
        FilePurpose::Custody,
    )
}

fn hash_file_digests(
    root: &Path,
    rel_path: &str,
    size_bytes: u64,
    expected_sha256: &str,
    expected_sha512: Option<&str>,
    purpose: FilePurpose,
) -> Result<()> {
    if crate::validation::validate_file_path(rel_path).is_err() {
        return Err(Error::new(
            "hash_mismatch",
            format!("{rel_path} hash_mismatch"),
        ));
    }
    // Walk every component. A directory symlink must not make the hash read outside the tree.
    let meta = match crate::verify::metadata_nofollow(root, rel_path)? {
        Some(meta) => meta,
        None => {
            return Err(Error::new(
                "hash_mismatch",
                format!("{rel_path} hash_mismatch"),
            ));
        }
    };
    if !meta.is_file() || meta.len() != size_bytes {
        return Err(Error::new(
            "hash_mismatch",
            format!("{rel_path} hash_mismatch"),
        ));
    }
    let path = crate::verify::local_path(root, rel_path);
    let hashed = purpose.hash(&path, size_bytes, rel_path)?;
    if hashed.sha256 != expected_sha256
        || expected_sha512.is_some_and(|expected| expected != hashed.sha512)
    {
        return Err(Error::new(
            "hash_mismatch",
            format!("{rel_path} hash_mismatch"),
        ));
    }
    Ok(())
}

struct CopyDisks<'a> {
    vault_id: &'a str,
    source: Option<&'a super::VolumeStatus>,
    destination: &'a super::VolumeStatus,
}

impl CopyDisks<'_> {
    fn check(&self) -> Result<()> {
        if let Some(source) = self.source {
            source.require_identity(self.vault_id)?;
        }
        self.destination.require_identity(self.vault_id)?;
        if self.destination.read_only {
            return Err(Error::new(
                "filesystem_read_only",
                "the destination volume is mounted read-only",
            ));
        }
        Ok(())
    }
}

fn copy_space(available: u64, pending: u64, manifest: u64, reserve: u64) -> Result<()> {
    let after_manifest = available.checked_sub(manifest).ok_or_else(|| {
        Error::new(
            "insufficient_space",
            "the destination cannot fit the bundle manifest",
        )
    })?;
    seal::reservation_fits(after_manifest, pending, reserve)
}

// Work only inside this plan's unpublished staging tree. Reclaim incomplete
// payloads and legacy scratch files before measuring the remaining capacity.
fn stage_payload_files(
    source: &Path,
    staging: &Path,
    files: &[ManifestFile],
    bundle: &[u8],
    disks: &CopyDisks<'_>,
    min_free_bytes: u64,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    disks.check()?;
    let mut pending: BTreeMap<_, _> = files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    if directory_exists(staging)? {
        for name in collect_files(staging)? {
            if let Some(file) = pending.get(name.as_str()) {
                match hash_file(staging, file) {
                    Ok(()) => {
                        pending.remove(name.as_str());
                        checkpoint()?;
                        continue;
                    }
                    Err(error) if error.code == "hash_mismatch" => {}
                    Err(error) => return Err(error),
                }
            }
            disks.check()?;
            fs::remove_file(crate::verify::local_path(staging, &name)).map_err(super::io)?;
        }
        // collect_files excludes this file. It will be regenerated, so free
        // its old allocation before reserving the new manifest on retry.
        disks.check()?;
        match fs::remove_file(staging.join(BUNDLE_NAME)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(super::io(error)),
        }
    }
    let needed = pending
        .values()
        .try_fold(0_u64, |sum, file| sum.checked_add(file.size_bytes))
        .ok_or_else(|| {
            Error::new(
                "size_overflow",
                "remaining staged payload exceeds u64 capacity",
            )
        })?;
    let admit = |bytes| {
        disks.check()?;
        let available = fs4::available_space(&disks.destination.path).map_err(super::io)?;
        copy_space(available, bytes, bundle.len() as u64, min_free_bytes)
    };
    admit(needed)?;
    if let Some(parent) = staging.parent() {
        fs::create_dir_all(parent).map_err(super::io)?;
        super::create_dir_all_synced(parent, staging)?;
    }
    for file in pending.into_values() {
        admit(file.size_bytes)?;
        copy_hashed(source, staging, file)?;
        checkpoint()?;
    }
    admit(0)?;
    seal::write_staged_manifest(&staging.join(BUNDLE_NAME), bundle)?;
    adoption::sync_dir(staging)?;
    disks.check()?;
    seal::reservation_fits(
        fs4::available_space(&disks.destination.path).map_err(super::io)?,
        0,
        min_free_bytes,
    )
}

fn copy_hashed(from_root: &Path, to_root: &Path, file: &ManifestFile) -> Result<()> {
    if crate::verify::metadata_nofollow(to_root, &file.path)?.is_some() {
        return Err(conflict());
    }
    if !crate::verify::metadata_nofollow(from_root, &file.path)?
        .is_some_and(|meta| meta.is_file() && meta.len() == file.size_bytes)
    {
        return Err(Error::new(
            "hash_mismatch",
            format!("{} hash_mismatch", file.path),
        ));
    }
    let to = crate::verify::local_path(to_root, &file.path);
    let from = crate::verify::local_path(from_root, &file.path);
    if let Some(parent) = to.parent() {
        super::create_dir_all_synced(to_root, parent)?;
    }
    let partial = adoption::partial_path(&to);
    check_path(&partial)?;
    match fs::symlink_metadata(&partial) {
        Ok(meta) => {
            if super::is_link_or_reparse(&meta) || !meta.is_file() {
                return Err(conflict());
            }
            fs::remove_file(&partial).map_err(super::io)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(super::io(error)),
    }
    let mut input = File::open(&from).map_err(super::io)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(super::io)?;
    let mut buffer = [0_u8; 64 * 1024];
    let mut count = 0_u64;
    loop {
        let length = match input.read(&mut buffer) {
            Ok(length) => length,
            Err(error) => {
                drop(output);
                let _ = fs::remove_file(&partial);
                return Err(super::io(error));
            }
        };
        if length == 0 {
            break;
        }
        count = count.saturating_add(length as u64);
        if count > file.size_bytes {
            drop(output);
            let _ = fs::remove_file(&partial);
            return Err(Error::new(
                "size_mismatch",
                format!("{} size_mismatch", file.path),
            ));
        }
        if let Err(error) = output.write_all(&buffer[..length]) {
            drop(output);
            let _ = fs::remove_file(&partial);
            return Err(super::io(error));
        }
    }
    if count != file.size_bytes {
        drop(output);
        let _ = fs::remove_file(&partial);
        return Err(Error::new(
            "size_mismatch",
            format!("{} size_mismatch", file.path),
        ));
    }
    if let Err(error) = output.sync_all() {
        drop(output);
        let _ = fs::remove_file(&partial);
        return Err(super::io(error));
    }
    drop(output);
    fs::rename(&partial, &to).map_err(super::io)?;
    if let Some(parent) = to.parent() {
        adoption::sync_dir(parent)?;
    }
    hash_file(to_root, file)
}

fn baseline_bundle(
    plan_id: &str,
    repo: &str,
    revision: &str,
    files: &[ManifestFile],
    sha512s: &BTreeMap<String, String>,
) -> Result<Vec<u8>> {
    let bundle_files: Vec<serde_json::Value> = files
        .iter()
        .map(|file| {
            let mut obj = serde_json::json!({
                "path": file.path,
                "sha256": file.sha256,
                "size_bytes": file.size_bytes,
            });
            if let Some(sha512) = sha512s.get(&file.path) {
                obj["sha512"] = serde_json::Value::String(sha512.clone());
            }
            obj
        })
        .collect();
    let document = serde_json::json!({
        "schema_version": 1,
        "bundle_id": plan_id,
        "source": Source {
            endpoint: "local".into(),
            repo_type: "model".into(),
            repo_id: repo.into(),
            requested_revision: revision.into(),
            resolved_revision: revision.into(),
            gated: false,
            private: false,
        },
        "profile": "local-baseline",
        "rights": {"license_id": "unreviewed", "status": "unreviewed"},
        "files": bundle_files,
        "excluded": [],
        "dependencies": [],
        "provenance": PROVENANCE_LOCAL_BASELINE,
    });
    let mut bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| Error::new("output_failed", error.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn baseline_id(repo: &str, revision: &str, files: &[ManifestFile]) -> Result<String> {
    #[derive(Serialize)]
    struct Identity<'a> {
        provenance: &'a str,
        repo_id: &'a str,
        resolved_revision: &'a str,
        files: &'a [ManifestFile],
    }
    let bytes = serde_json::to_vec(&Identity {
        provenance: PROVENANCE_LOCAL_BASELINE,
        repo_id: repo,
        resolved_revision: revision,
        files,
    })
    .map_err(|error| Error::new("output_failed", error.to_string()))?;
    Ok(digest(&bytes))
}

fn consistent_plan(
    catalog: &Catalog,
    plan_id: &str,
    files: &[ManifestFile],
) -> Result<Option<String>> {
    let mut query = catalog
        .db
        .prepare("SELECT plan_id, manifest FROM custody ORDER BY plan_id")
        .map_err(super::db)?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(super::db)?;
    for row in rows {
        let (id, manifest) = row.map_err(super::db)?;
        if id == plan_id {
            continue;
        }
        if parse_manifest(&manifest).ok().as_deref() == Some(files) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn parse_manifest(text: &str) -> Result<Vec<ManifestFile>> {
    let mut files: Vec<ManifestFile> = serde_json::from_str(text)
        .map_err(|_| Error::new("invalid_catalog", "custody manifest is invalid"))?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    if crate::validation::unique_paths(files.iter().map(|file| file.path.as_str())).is_err() {
        return Err(Error::new("invalid_catalog", "custody manifest is invalid"));
    }
    Ok(files)
}

fn manifest_json(files: &[ManifestFile]) -> Result<String> {
    let entries = files
        .iter()
        .map(|file| {
            serde_json::json!({
                "path": file.path,
                "sha256": file.sha256,
                "size_bytes": file.size_bytes,
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_string(&entries).map_err(|error| Error::new("output_failed", error.to_string()))
}

fn same_files(published: &[seal::PublishedFile], files: &[ManifestFile]) -> bool {
    published.len() == files.len()
        && published.iter().zip(files).all(|(left, right)| {
            left.path == right.path
                && left.sha256 == right.sha256
                && left.size_bytes == right.size_bytes
        })
}

fn mounted<'a>(current: &'a super::Status, label: &str) -> Result<&'a super::VolumeStatus> {
    let volume = current
        .volumes
        .iter()
        .find(|volume| volume.label == label)
        .ok_or_else(|| Error::new("unknown_volume", "the named volume is not in this vault"))?;
    if volume.state != "mounted" {
        return Err(Error::new(
            "volume_unavailable",
            "connect the configured destination disk with its original identity",
        ));
    }
    Ok(volume)
}

/// Sorted regular payload paths, excluding the root bundle manifest.
pub(super) fn collect_files(root: &Path) -> Result<Vec<String>> {
    collect_payload(root, false, usize::MAX)
}

fn collect_payload(root: &Path, tools: bool, file_limit: usize) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(super::io)? {
            let entry = entry.map_err(super::io)?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(super::io)?;
            if linked(&meta) {
                return Err(Error::new(
                    "unsafe_path",
                    "payload trees cannot contain links or reparse points",
                ));
            }
            if tools {
                let name = entry.file_name();
                let hidden = name.as_encoded_bytes().starts_with(b".");
                #[cfg(windows)]
                let hidden = hidden || {
                    use std::os::windows::fs::MetadataExt;
                    meta.file_attributes() & 0x2 != 0
                };
                if hidden
                    || (dir == root
                        && name
                            .to_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(BUNDLE_NAME)))
                {
                    return Err(Error::new(
                        "unsafe_tool_source",
                        "Choose a dedicated tool folder without hidden entries or a root bundle manifest.",
                    ));
                }
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                return Err(Error::new(
                    "unsafe_path",
                    "payload tree contains a non-regular file",
                ));
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| Error::new("unsafe_path", "payload path escaped its root"))?;
            let mut parts = Vec::new();
            for component in relative.components() {
                let Some(text) = component.as_os_str().to_str() else {
                    return Err(Error::new("unsafe_path", "payload paths must be UTF-8"));
                };
                parts.push(text);
            }
            let text = parts.join("/");
            if text == BUNDLE_NAME {
                continue;
            }
            crate::validation::validate_file_path(&text)?;
            files.push(text);
            if files.len() > file_limit {
                return Err(Error::new(
                    "too_many_files",
                    "a local baseline is limited to 1024 files",
                ));
            }
        }
    }
    files.sort();
    crate::validation::unique_paths(files.iter().map(String::as_str))?;
    Ok(files)
}

fn count_rows(catalog: &super::Catalog, table: &str) -> Result<i64> {
    let sql = match table {
        "custody" => "SELECT COUNT(*) FROM custody",
        "replicas" => "SELECT COUNT(*) FROM replicas",
        _ => {
            return Err(Error::new("catalog_failed", "unknown catalog table"));
        }
    };
    catalog
        .db
        .query_row(sql, [], |row| row.get(0))
        .map_err(super::db)
}

fn replica_view(
    row: &CustodyRow,
    volume_label: &str,
    path: PathBuf,
    file_count: usize,
    size_bytes: u64,
) -> Replica {
    Replica {
        schema_version: 1,
        status: "replicated",
        plan_id: row.plan_id.clone(),
        repo_id: row.repo.clone(),
        resolved_revision: row.revision.clone(),
        provenance: row.provenance.clone(),
        volume_label: volume_label.into(),
        path,
        file_count,
        size_bytes,
        failure_domain: "unlabeled",
        transfer_authorized: false,
        workspace_bytes: None,
    }
}

fn baseline_view(
    plan_id: String,
    repo: String,
    revision: &str,
    path: PathBuf,
    file_count: usize,
    size_bytes: u64,
    consistent_with: Option<String>,
) -> BaselineImport {
    BaselineImport {
        schema_version: 1,
        status: "imported",
        plan_id,
        repo_id: repo,
        resolved_revision: revision.into(),
        provenance: PROVENANCE_LOCAL_BASELINE,
        path,
        file_count,
        size_bytes,
        consistent_with,
        transfer_authorized: false,
        workspace_bytes: None,
    }
}

fn conflict() -> Error {
    Error::new(
        "destination_conflict",
        "the published tree does not match this revision and was left in place",
    )
}

pub(super) fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn directory_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if linked(&meta) => Err(Error::new("unsafe_path", "a symlink is not a seal")),
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(Error::new(
            "unsafe_path",
            "the destination is not a directory",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(super::io(error)),
    }
}

fn linked(meta: &fs::Metadata) -> bool {
    let linked = meta.file_type().is_symlink();
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        linked || meta.file_attributes() & 0x400 != 0
    };
    linked
}

#[cfg(test)]
#[path = "tests/restore.rs"]
mod tests;
