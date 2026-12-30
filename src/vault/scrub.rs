//! Bounded offline bit-rot scrubbing and deterministic replica repair.
//! Never contacts the network, never deletes damaged files automatically, and
//! keeps writer-lock and symlink protections active throughout.
use super::{
    Catalog, adoption, check_path, create_dir_all_synced, db, identities, is_link_or_reparse,
    open_catalog, report, restore, seal, watch::unix_now,
};
use crate::{
    Config, Error, Result, filesystem, integrity::hash_exact, inventory::HashAlgorithm, verify,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ScrubEntry {
    pub copy_kind: String,
    pub plan_id: String,
    pub volume_label: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub size_bytes: u64,
    pub status: &'static str,
    pub detail: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ScrubReport {
    pub schema_version: u32,
    pub ok: bool,
    pub status: &'static str,
    pub checked_copies: usize,
    pub verified_copies: usize,
    pub damaged_copies: usize,
    pub skipped_offline: usize,
    pub deferred_copies: usize,
    /// Entire declared payload of each attempted copy, even on early failure.
    pub bytes_charged: u64,
    pub bytes_verified: u64,
    pub budget_reached: bool,
    pub max_bytes: Option<u64>,
    pub oldest_first: bool,
    pub entries: Vec<ScrubEntry>,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RepairReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub direction: &'static str,
    pub source_volume: String,
    pub target_volume: String,
    pub repaired_files: Vec<String>,
    pub verified_bytes: u64,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

struct CopyCandidate {
    copy_kind: String,
    plan_id: String,
    volume_label: String,
    repo_id: String,
    resolved_revision: String,
    provenance: String,
    relative_dir: String,
    manifest: String,
}

impl CopyCandidate {
    fn entry(self, size_bytes: u64, status: &'static str, detail: String) -> ScrubEntry {
        ScrubEntry {
            copy_kind: self.copy_kind,
            plan_id: self.plan_id,
            volume_label: self.volume_label,
            repo_id: self.repo_id,
            resolved_revision: self.resolved_revision,
            size_bytes,
            status,
            detail,
        }
    }
}

#[derive(Deserialize)]
struct CatalogManifestEntry {
    path: String,
    sha256: String,
    size_bytes: u64,
}

pub(super) fn validated_bundle_dir(
    vol_path: &Path,
    repo_id: &str,
    revision: &str,
    relative_dir: &str,
) -> Result<PathBuf> {
    if !adoption::valid_relative_dir(repo_id, revision, relative_dir)
        || !restore::safe_relative(relative_dir)
    {
        return Err(Error::new(
            "unsafe_vault_path",
            "catalog relative_dir is invalid",
        ));
    }
    let dir = vol_path.join(relative_dir);
    check_path(&dir)?;
    Ok(dir)
}

/// Best-effort record into `verification_history` (schema 12).
pub(super) fn record_verification(
    catalog: &Catalog,
    copy_kind: &str,
    plan_id: &str,
    volume_label: &str,
    status: &str,
    detail: &str,
    now: u64,
) -> Result<()> {
    let has_table: bool = catalog
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='verification_history')",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if !has_table {
        return Ok(());
    }
    let now_i64 = i64::try_from(now).unwrap_or(i64::MAX);
    let trimmed: String = detail.chars().take(300).collect();
    catalog
        .db
        .execute(
            "INSERT INTO verification_history
                (copy_kind, plan_id, volume_label, last_verified_at, status, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(copy_kind, plan_id, volume_label) DO UPDATE SET
                last_verified_at = excluded.last_verified_at,
                status = excluded.status,
                detail = excluded.detail",
            params![copy_kind, plan_id, volume_label, now_i64, status, trimmed],
        )
        .map_err(db)?;
    Ok(())
}

/// Verify oldest or unverified custody and replica bundles within an optional
/// payload budget. Defer whole copies that do not fit and keep looking for
/// smaller copies. Never modifies or deletes damaged files.
pub fn scrub(config: &Config, max_bytes: Option<u64>, oldest_first: bool) -> Result<ScrubReport> {
    let now = unix_now()?;
    let catalog = open_catalog(config, false)?;
    let status = report(&catalog, config)?;
    let order = if oldest_first {
        "h.last_verified_at IS NOT NULL, COALESCE(h.last_verified_at, 0) ASC, q.plan_id ASC, q.copy_kind ASC, q.volume_label ASC"
    } else {
        "q.plan_id ASC, q.copy_kind ASC, q.volume_label ASC"
    };
    let sql = format!(
        "SELECT q.copy_kind, q.plan_id, q.volume_label, q.repo_id, q.resolved_revision,
                q.provenance, q.relative_dir, q.manifest
         FROM (
             SELECT 'custody' AS copy_kind, plan_id, volume_label, repo_id, resolved_revision,
                    provenance, relative_dir, manifest
             FROM custody
             UNION ALL
             SELECT 'replica' AS copy_kind, r.plan_id, r.volume_label, c.repo_id,
                    c.resolved_revision, c.provenance, r.relative_dir, r.manifest
             FROM replicas r JOIN custody c ON c.plan_id = r.plan_id
         ) q
         LEFT JOIN verification_history h
           ON h.copy_kind = q.copy_kind AND h.plan_id = q.plan_id AND h.volume_label = q.volume_label
         ORDER BY {order}"
    );
    let mut stmt = catalog.db.prepare(&sql).map_err(db)?;
    let rows: Vec<CopyCandidate> = stmt
        .query_map([], |r| {
            Ok(CopyCandidate {
                copy_kind: r.get(0)?,
                plan_id: r.get(1)?,
                volume_label: r.get(2)?,
                repo_id: r.get(3)?,
                resolved_revision: r.get(4)?,
                provenance: r.get(5)?,
                relative_dir: r.get(6)?,
                manifest: r.get(7)?,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    drop(stmt);

    let mut entries = Vec::new();
    let mut checked_copies = 0usize;
    let mut verified_copies = 0usize;
    let mut damaged_copies = 0usize;
    let mut skipped_offline = 0usize;
    let mut deferred_copies = 0usize;
    let mut bytes_charged = 0u64;
    let mut bytes_verified = 0u64;

    for row in rows {
        let measured = crate::collection::measured_total(&row.manifest);
        let Some(vol) = status.volumes.iter().find(|v| v.label == row.volume_label) else {
            skipped_offline += 1;
            entries.push(row.entry(
                measured.unwrap_or(0),
                "skipped_offline",
                "volume is not configured".into(),
            ));
            continue;
        };
        if vol.state != "mounted" {
            skipped_offline += 1;
            entries.push(row.entry(
                measured.unwrap_or(0),
                "skipped_offline",
                format!("volume state is {}", vol.state),
            ));
            continue;
        }
        if let (Some(limit), Some(size)) = (max_bytes, measured)
            && size > limit - bytes_charged
        {
            deferred_copies += 1;
            entries.push(row.entry(
                size,
                "deferred_budget",
                format!("needs {size} bytes, {} bytes remain", limit - bytes_charged),
            ));
            continue;
        }
        // A damaged last byte can cost as much as a successful verification.
        // An invalid or overflowing total must never authorize a free read.
        let result = measured
            .ok_or_else(|| {
                Error::new(
                    "invalid_manifest",
                    "catalog payload size is invalid or overflows",
                )
            })
            .and_then(|size| {
                bytes_charged = bytes_charged.saturating_add(size);
                validated_bundle_dir(
                    &vol.path,
                    &row.repo_id,
                    &row.resolved_revision,
                    &row.relative_dir,
                )
            })
            .and_then(|copy_dir| {
                verify_copy_dir_with_manifest(
                    &copy_dir,
                    &row.plan_id,
                    &row.repo_id,
                    &row.resolved_revision,
                    &row.copy_kind,
                    &row.provenance,
                    Some(&row.manifest),
                    false,
                )
            });
        checked_copies += 1;
        match result {
            Ok(verified_len) => {
                verified_copies += 1;
                bytes_verified = bytes_verified.saturating_add(verified_len);
                if !config.inspect_only {
                    record_verification(
                        &catalog,
                        &row.copy_kind,
                        &row.plan_id,
                        &row.volume_label,
                        "verified",
                        "all bundle SHA-256 and recorded SHA-512 digests matched",
                        now,
                    )?;
                }
                entries.push(row.entry(
                    verified_len,
                    "verified",
                    "all bundle digests matched".into(),
                ));
            }
            Err(error) => {
                damaged_copies += 1;
                if !config.inspect_only {
                    record_verification(
                        &catalog,
                        &row.copy_kind,
                        &row.plan_id,
                        &row.volume_label,
                        "damaged",
                        &error.message,
                        now,
                    )?;
                }
                entries.push(row.entry(measured.unwrap_or(0), "damaged", error.message));
            }
        }
    }
    let ok = damaged_copies == 0;
    let budget_reached = deferred_copies != 0;
    Ok(ScrubReport {
        schema_version: 1,
        ok,
        status: if !ok {
            "damage_detected"
        } else if budget_reached || skipped_offline != 0 {
            "partial"
        } else {
            "scrubbed"
        },
        checked_copies,
        verified_copies,
        damaged_copies,
        skipped_offline,
        deferred_copies,
        bytes_charged,
        bytes_verified,
        budget_reached,
        max_bytes,
        oldest_first,
        entries,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

/// Repair a damaged or incomplete custody copy from a verified mounted replica,
/// or repair a damaged replica from verified primary custody.
pub fn repair(
    config: &Config,
    plan_id: &str,
    from_replica: Option<&str>,
    to_replica: Option<&str>,
) -> Result<RepairReport> {
    if from_replica.is_some() && to_replica.is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "choose either --from-replica or --to-replica, not both",
        ));
    }
    let now = unix_now()?;
    let catalog = open_catalog(config, false)?;
    let owner = identities(&catalog, config)?;
    let status = report(&catalog, config)?;
    let (custody_vol, repo_id, revision, custody_rel, provenance, custody_manifest): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = catalog
        .db
        .query_row(
            "SELECT volume_label, repo_id, resolved_revision, relative_dir, provenance, manifest FROM custody WHERE plan_id = ?1",
            [plan_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(db)?
        .ok_or_else(|| Error::new("plan_not_found", "no custody record found for this plan"))?;

    let (
        direction,
        source_label,
        source_rel,
        source_manifest,
        source_kind,
        target_label,
        target_rel,
        target_manifest,
        target_kind,
    ) = if let Some(replica_label) = to_replica {
        let (replica_rel, replica_manifest): (String, String) = catalog
            .db
            .query_row(
                "SELECT relative_dir, manifest FROM replicas WHERE plan_id = ?1 AND volume_label = ?2",
                params![plan_id, replica_label],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db)?
            .ok_or_else(|| {
                Error::new(
                    "replica_not_found",
                    "no replica recorded on the named target volume",
                )
            })?;
        (
            "custody_to_replica",
            custody_vol,
            custody_rel,
            custody_manifest,
            "custody",
            replica_label.to_owned(),
            replica_rel,
            replica_manifest,
            "replica",
        )
    } else {
        let replica_row: (String, String, String) = if let Some(label) = from_replica {
            let (rel, manifest): (String, String) = catalog
                .db
                .query_row(
                    "SELECT relative_dir, manifest FROM replicas WHERE plan_id = ?1 AND volume_label = ?2",
                    params![plan_id, label],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(db)?
                .ok_or_else(|| {
                    Error::new(
                        "replica_not_found",
                        "no replica recorded on the named donor volume",
                    )
                })?;
            (label.to_owned(), rel, manifest)
        } else {
            catalog
                .db
                .query_row(
                    "SELECT volume_label, relative_dir, manifest FROM replicas WHERE plan_id = ?1 ORDER BY volume_label LIMIT 1",
                    [plan_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(db)?
                .ok_or_else(|| {
                    Error::new(
                        "replica_not_found",
                        "no replica available to repair primary custody",
                    )
                })?
        };
        (
            "replica_to_custody",
            replica_row.0,
            replica_row.1,
            replica_row.2,
            "replica",
            custody_vol,
            custody_rel,
            custody_manifest,
            "custody",
        )
    };

    let source_vol = status
        .volumes
        .iter()
        .find(|v| v.label == source_label && v.state == "mounted")
        .ok_or_else(|| Error::new("volume_unavailable", "donor volume is not mounted"))?;
    let target_vol = status
        .volumes
        .iter()
        .find(|v| v.label == target_label && v.state == "mounted" && !v.read_only)
        .ok_or_else(|| {
            Error::new(
                "volume_unavailable",
                "target volume must be mounted and writable",
            )
        })?;
    source_vol.require_identity(&owner.vault_id)?;
    target_vol.require_identity(&owner.vault_id)?;
    filesystem::admit(&target_vol.path, filesystem::Purpose::Payload)?;
    let source_dir = validated_bundle_dir(&source_vol.path, &repo_id, &revision, &source_rel)?;
    let target_dir = validated_bundle_dir(&target_vol.path, &repo_id, &revision, &target_rel)?;
    // Fully verify the donor before touching any target bytes.
    verify_copy_dir_with_manifest(
        &source_dir,
        plan_id,
        &repo_id,
        &revision,
        source_kind,
        &provenance,
        Some(&source_manifest),
        false,
    )
    .map_err(|e| {
        Error::new(
            "donor_damaged",
            format!(
                "refusing to repair from unverified donor {source_label}: {}",
                e.message
            ),
        )
    })?;
    let donor_bundle_bytes =
        seal::read_capped(&source_dir.join(seal::BUNDLE_NAME), seal::BUNDLE_CAP)?;
    let donor_bundle = seal::parse_published_bundle(&donor_bundle_bytes)?;
    check_path(&target_dir)?;
    create_dir_all_synced(&target_vol.path, &target_dir)?;
    let mut repaired_files = Vec::new();
    for file in &donor_bundle.files {
        let src_path = verify::local_path(&source_dir, &file.path);
        let dst_path = verify::local_path(&target_dir, &file.path);
        check_path(&dst_path)?;
        if file_matches_bundle(&dst_path, file)? {
            continue;
        }
        atomic_copy_file(&target_vol.path, &src_path, &dst_path)?;
        repaired_files.push(file.path.clone());
    }
    let target_bundle_path = target_dir.join(seal::BUNDLE_NAME);
    check_path(&target_bundle_path)?;
    let needs_bundle = match fs::symlink_metadata(&target_bundle_path) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) || !meta.is_file() {
                true
            } else {
                match seal::read_capped(&target_bundle_path, seal::BUNDLE_CAP) {
                    Ok(existing) => existing != donor_bundle_bytes,
                    Err(_) => true,
                }
            }
        }
        Err(_) => true,
    };
    if needs_bundle {
        atomic_write_bytes(&target_bundle_path, &donor_bundle_bytes)?;
        repaired_files.push(seal::BUNDLE_NAME.to_owned());
    }
    let verified_bytes = verify_copy_dir_with_manifest(
        &target_dir,
        plan_id,
        &repo_id,
        &revision,
        target_kind,
        &provenance,
        Some(&target_manifest),
        false,
    )?;
    record_verification(
        &catalog,
        target_kind,
        plan_id,
        &target_label,
        "verified",
        "repaired and verified from donor bundle",
        now,
    )?;
    Ok(RepairReport {
        schema_version: 1,
        status: if repaired_files.is_empty() {
            "already_healthy"
        } else {
            "repaired"
        },
        plan_id: plan_id.to_owned(),
        direction,
        source_volume: source_label,
        target_volume: target_label,
        repaired_files,
        verified_bytes,
        network_contact: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
pub(super) fn verify_copy_dir(
    directory: &Path,
    plan_id: &str,
    repo_id: &str,
    revision: &str,
) -> Result<u64> {
    verify_copy_dir_with_manifest(
        directory, plan_id, repo_id, revision, "custody", "", None, true,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_copy_dir_with_manifest(
    directory: &Path,
    plan_id: &str,
    repo_id: &str,
    revision: &str,
    copy_kind: &str,
    provenance: &str,
    manifest_json: Option<&str>,
    require_bundle_manifest: bool,
) -> Result<u64> {
    check_path(directory)?;
    let catalog_files: Option<Vec<CatalogManifestEntry>> = match manifest_json {
        Some(json) => {
            let entries: Vec<CatalogManifestEntry> = serde_json::from_str(json).map_err(|_| {
                Error::new("invalid_manifest", "catalog manifest JSON is malformed")
            })?;
            if entries.is_empty() {
                return Err(Error::new("invalid_manifest", "catalog manifest is empty"));
            }
            for entry in &entries {
                crate::validation::validate_file_path(&entry.path)?;
                crate::validation::validate_hex(&entry.sha256, 64)?;
            }
            Some(entries)
        }
        None => None,
    };
    let bundle_path = directory.join(seal::BUNDLE_NAME);
    let has_bundle = match fs::symlink_metadata(&bundle_path) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) || !meta.is_file() {
                return Err(Error::new(
                    "unsafe_vault_path",
                    "bundle manifest must be a regular file",
                ));
            }
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(super::io(e)),
    };
    let allow_manifestless_adopted = !require_bundle_manifest
        && copy_kind == "custody"
        && provenance == adoption::PROVENANCE_LOCAL_UPSTREAM
        && catalog_files.is_some();
    if has_bundle || !allow_manifestless_adopted {
        let bundle = seal::read_published_bundle(&bundle_path)?;
        if bundle.bundle_id != plan_id
            || !bundle.repo_id.eq_ignore_ascii_case(repo_id)
            || bundle.resolved_revision != revision
        {
            return Err(Error::new(
                "bundle_identity_mismatch",
                "bundle identity does not match catalog record",
            ));
        }
        if let Some(expected) = &catalog_files {
            let cat_map: BTreeMap<&str, (u64, &str)> = expected
                .iter()
                .map(|e| (e.path.as_str(), (e.size_bytes, e.sha256.as_str())))
                .collect();
            let bun_map: BTreeMap<&str, (u64, &str)> = bundle
                .files
                .iter()
                .map(|e| (e.path.as_str(), (e.size_bytes, e.sha256.as_str())))
                .collect();
            if cat_map != bun_map {
                return Err(Error::new(
                    "bundle_identity_mismatch",
                    "bundle manifest files do not match catalog record",
                ));
            }
        }
        let sizes = crate::integrity::map_bounded(&bundle.files, 4, |file| {
            verify_one_file(
                directory,
                &file.path,
                file.size_bytes,
                &file.sha256,
                file.sha512.as_deref(),
            )
        })?;
        return Ok(sizes.into_iter().fold(0u64, |acc, s| acc.saturating_add(s)));
    }
    let expected = catalog_files.expect("checked above");
    let sizes = crate::integrity::map_bounded(&expected, 4, |file| {
        verify_one_file(directory, &file.path, file.size_bytes, &file.sha256, None)
    })?;
    Ok(sizes.into_iter().fold(0u64, |acc, s| acc.saturating_add(s)))
}

fn verify_one_file(
    directory: &Path,
    rel_path: &str,
    size_bytes: u64,
    sha256: &str,
    sha512: Option<&str>,
) -> Result<u64> {
    verify::metadata_nofollow(directory, rel_path)?;
    let path = verify::local_path(directory, rel_path);
    let meta = fs::symlink_metadata(&path)
        .map_err(|_| Error::new("file_missing", format!("{rel_path} is missing from bundle")))?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() != size_bytes {
        return Err(Error::new(
            "hash_mismatch",
            format!("{rel_path} size or file type mismatch"),
        ));
    }
    let hashed = hash_exact(
        File::open(&path).map_err(super::io)?,
        size_bytes,
        HashAlgorithm::Sha256,
        |_| {},
    )?;
    if hashed.sha256 != sha256 {
        return Err(Error::new(
            "hash_mismatch",
            format!("{rel_path} SHA-256 mismatch"),
        ));
    }
    if let Some(expected_sha512) = sha512
        && hashed.sha512 != expected_sha512
    {
        return Err(Error::new(
            "hash_mismatch",
            format!("{rel_path} SHA-512 mismatch"),
        ));
    }
    Ok(size_bytes)
}

fn file_matches_bundle(path: &Path, file: &seal::PublishedFile) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(super::io(e)),
    };
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() != file.size_bytes {
        return Ok(false);
    }
    let Ok(hashed) = hash_exact(
        File::open(path).map_err(super::io)?,
        file.size_bytes,
        HashAlgorithm::Sha256,
        |_| {},
    ) else {
        return Ok(false);
    };
    if hashed.sha256 != file.sha256 {
        return Ok(false);
    }
    if let Some(expected_sha512) = file.sha512.as_deref()
        && hashed.sha512 != expected_sha512
    {
        return Ok(false);
    }
    Ok(true)
}

fn reject_non_regular_if_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) || !meta.is_file() {
                return Err(Error::new(
                    "unsafe_vault_path",
                    "repair destination must not be a symlink, reparse point, or directory",
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(super::io(e)),
    }
}

fn atomic_write_bytes(dst: &Path, bytes: &[u8]) -> Result<()> {
    let partial = adoption::partial_path(dst);
    check_path(&partial)?;
    check_path(dst)?;
    reject_non_regular_if_present(dst)?;
    if reject_non_regular_if_present(&partial)? {
        fs::remove_file(&partial).map_err(super::io)?;
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(super::io)?;
    let res = output.write_all(bytes).and_then(|()| output.sync_all());
    drop(output);
    if let Err(e) = res {
        let _ = fs::remove_file(&partial);
        return Err(super::io(e));
    }
    fs::rename(&partial, dst).map_err(|e| {
        let _ = fs::remove_file(&partial);
        super::io(e)
    })?;
    if let Some(parent) = dst.parent() {
        adoption::sync_dir(parent)?;
    }
    Ok(())
}

fn atomic_copy_file(volume_root: &Path, src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        create_dir_all_synced(volume_root, parent)?;
    }
    let partial = adoption::partial_path(dst);
    check_path(&partial)?;
    check_path(dst)?;
    reject_non_regular_if_present(dst)?;
    if reject_non_regular_if_present(&partial)? {
        fs::remove_file(&partial).map_err(super::io)?;
    }
    let mut input = File::open(src).map_err(super::io)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(super::io)?;
    let copy_res = (|| -> std::io::Result<()> {
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
        }
        output.sync_all()
    })();
    drop(output);
    if let Err(e) = copy_res {
        let _ = fs::remove_file(&partial);
        return Err(super::io(e));
    }
    fs::rename(&partial, dst).map_err(|e| {
        let _ = fs::remove_file(&partial);
        super::io(e)
    })?;
    if let Some(parent) = dst.parent() {
        adoption::sync_dir(parent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sealed_pair() -> (tempfile::TempDir, Config, String, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let primary = root.join("primary");
        let backup = root.join("backup");
        let mut config = Config::default_for(root.join("catalog"), primary.clone());
        config.volumes.push(crate::config::Volume {
            label: "backup".into(),
            path: backup.clone(),
        });
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("model.bin"), b"0123456789abcdef").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/model",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        crate::vault::replica(&config, &imported.plan_id, "backup").unwrap();
        (dir, config, imported.plan_id, primary, backup)
    }

    #[test]
    fn scrub_defers_oversized_copies_without_advancing_their_history() {
        let (dir, config, large, _, _) = sealed_pair();
        let src = fs::canonicalize(dir.path()).unwrap().join("small");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("weights.bin"), b"tiny").unwrap();
        let small = crate::vault::import_baseline(
            &config,
            &src,
            "example/small",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        let catalog = open_catalog(&config, false).unwrap();
        record_verification(&catalog, "custody", &large, "primary", "verified", "", 1).unwrap();
        record_verification(&catalog, "replica", &large, "backup", "verified", "", 1).unwrap();
        record_verification(
            &catalog,
            "custody",
            &small.plan_id,
            "primary",
            "verified",
            "",
            2,
        )
        .unwrap();
        drop(catalog);

        let pass = scrub(&config, Some(4), true).unwrap();
        assert!(pass.ok && pass.budget_reached);
        assert_eq!(pass.status, "partial");
        assert_eq!((pass.checked_copies, pass.verified_copies), (1, 1));
        assert_eq!((pass.bytes_charged, pass.bytes_verified), (4, 4));
        assert_eq!(pass.deferred_copies, 2);
        assert_eq!(pass.entries.len(), 3);
        for entry in &pass.entries[..2] {
            assert_eq!(entry.plan_id, large);
            assert_eq!(entry.status, "deferred_budget");
            assert_eq!(entry.size_bytes, 16);
            assert_eq!(entry.detail, "needs 16 bytes, 4 bytes remain");
        }
        assert_eq!(pass.entries[2].plan_id, small.plan_id);
        assert_eq!(pass.entries[2].status, "verified");
        assert!(crate::present::render_scrub(&pass, 80).contains("deferred_budget"));
        let catalog = open_catalog(&config, false).unwrap();
        let unchanged: i64 = catalog
            .db
            .query_row(
                "SELECT count(*) FROM verification_history WHERE plan_id=?1 AND last_verified_at=1",
                [&large],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unchanged, 2);
        drop(catalog);

        let next = scrub(&config, Some(32), true).unwrap();
        assert_eq!(next.verified_copies, 2);
        assert_eq!(next.entries[2].status, "deferred_budget");
        assert_eq!(next.entries[2].plan_id, small.plan_id);
        assert_eq!(next.bytes_charged, 32);
    }

    #[test]
    fn scrub_charges_failed_copy_and_still_reports_offline_volumes() {
        let (_dir, config, plan, primary, backup) = sealed_pair();
        let catalog = open_catalog(&config, false).unwrap();
        let rel: String = catalog
            .db
            .query_row(
                "SELECT relative_dir FROM custody WHERE plan_id=?1",
                [&plan],
                |r| r.get(0),
            )
            .unwrap();
        drop(catalog);
        let file = primary.join(rel).join("model.bin");
        fs::write(&file, b"0123456789abcdeX").unwrap();
        let pass = scrub(&config, Some(16), false).unwrap();
        assert!(!pass.ok && pass.budget_reached);
        assert_eq!(pass.status, "damage_detected");
        assert_eq!((pass.bytes_charged, pass.bytes_verified), (16, 0));
        assert_eq!((pass.damaged_copies, pass.deferred_copies), (1, 1));
        assert_eq!(pass.entries[1].status, "deferred_budget");
        assert_eq!(fs::read(file).unwrap(), b"0123456789abcdeX");

        fs::rename(&backup, backup.with_extension("off")).unwrap();
        let paused = scrub(&config, Some(0), false).unwrap();
        assert_eq!(paused.status, "partial");
        assert_eq!((paused.checked_copies, paused.bytes_charged), (0, 0));
        assert_eq!((paused.deferred_copies, paused.skipped_offline), (1, 1));
        assert_eq!(paused.entries[1].status, "skipped_offline");
    }

    #[test]
    fn scrub_rejects_overflow_before_hashing_and_checks_the_next_copy() {
        let (_dir, config, plan, _, _) = sealed_pair();
        let catalog = open_catalog(&config, false).unwrap();
        let manifest = serde_json::json!([
            {"path":"a","sha256":"0".repeat(64),"size_bytes":u64::MAX},
            {"path":"b","sha256":"1".repeat(64),"size_bytes":1},
        ]);
        catalog
            .db
            .execute(
                "UPDATE custody SET manifest=?1 WHERE plan_id=?2",
                params![manifest.to_string(), plan],
            )
            .unwrap();
        drop(catalog);
        let pass = scrub(&config, Some(16), false).unwrap();
        assert_eq!(pass.damaged_copies, 1);
        assert_eq!(pass.entries[0].status, "damaged");
        assert!(pass.entries[0].detail.contains("overflows"));
        assert_eq!(pass.entries[1].status, "verified");
        assert_eq!(pass.bytes_charged, 16);
        assert!(!pass.budget_reached);
    }

    #[test]
    fn scrub_detects_bitrot_without_deleting_and_repair_heals_from_replica() {
        let (_dir, config, plan_id, primary, backup) = sealed_pair();
        let healthy = scrub(&config, None, true).unwrap();
        assert!(healthy.ok);
        assert_eq!(healthy.verified_copies, 2);
        assert_eq!(healthy.damaged_copies, 0);

        // Byte-budget smaller than both copies stops after one copy.
        let budgeted = scrub(&config, Some(20), true).unwrap();
        assert!(budgeted.budget_reached);
        assert_eq!(budgeted.checked_copies, 1);

        // Flip one byte in primary custody and confirm scrub detects it without deleting.
        let catalog = open_catalog(&config, false).unwrap();
        let rel: String = catalog
            .db
            .query_row(
                "SELECT relative_dir FROM custody WHERE plan_id = ?1",
                [&plan_id],
                |r| r.get(0),
            )
            .unwrap();
        drop(catalog);
        let damaged_file = primary.join(&rel).join("model.bin");
        fs::write(&damaged_file, b"X123456789abcdef").unwrap();
        let detected = scrub(&config, None, true).unwrap();
        assert!(!detected.ok);
        assert_eq!(detected.damaged_copies, 1);
        assert!(damaged_file.exists());
        let scrub_text = crate::present::render_scrub(&detected, 80);
        assert!(scrub_text.contains("damage_detected"));
        assert!(scrub_text.contains("damaged"));
        let brief = crate::vault::brief(&config).unwrap();
        assert_eq!(brief.damaged_copies, 1);
        let brief_text = crate::present::render_brief(&brief, false, 80);
        assert!(brief_text.contains("damaged copies"));

        // Repair primary custody from the healthy backup replica.
        let healed = repair(&config, &plan_id, Some("backup"), None).unwrap();
        assert_eq!(healed.status, "repaired");
        assert_eq!(healed.direction, "replica_to_custody");
        assert_eq!(healed.repaired_files, vec!["model.bin"]);
        let repair_text = crate::present::render_repair(&healed, 80);
        assert!(repair_text.contains("repaired"));
        assert!(repair_text.contains("model.bin"));
        assert_eq!(fs::read(&damaged_file).unwrap(), b"0123456789abcdef");

        // Now corrupt the backup replica and verify repair refuses a damaged donor,
        // then heals the replica from verified primary custody.
        let replica_file = backup.join(&rel).join("model.bin");
        fs::write(&replica_file, b"Y123456789abcdef").unwrap();
        let err = repair(&config, &plan_id, Some("backup"), None).unwrap_err();
        assert_eq!(err.code, "donor_damaged");
        let healed_rep = repair(&config, &plan_id, None, Some("backup")).unwrap();
        assert_eq!(healed_rep.status, "repaired");
        assert_eq!(healed_rep.direction, "custody_to_replica");
        assert_eq!(fs::read(&replica_file).unwrap(), b"0123456789abcdef");

        // Healthy second repair reports already_healthy; auto-select donor works.
        let noop = repair(&config, &plan_id, None, None).unwrap();
        assert_eq!(noop.status, "already_healthy");
        assert!(noop.repaired_files.is_empty());

        // Exercise validation/error branches on repair and scrub ordering.
        assert_eq!(
            repair(&config, &plan_id, Some("backup"), Some("backup"))
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(
            repair(&config, &"0".repeat(64), None, None)
                .unwrap_err()
                .code,
            "plan_not_found"
        );
        assert_eq!(
            repair(&config, &plan_id, Some("missing"), None)
                .unwrap_err()
                .code,
            "replica_not_found"
        );
        assert_eq!(
            repair(&config, &plan_id, None, Some("missing"))
                .unwrap_err()
                .code,
            "replica_not_found"
        );
        let ordered = scrub(&config, None, false).unwrap();
        assert!(ordered.ok);
        let ok_text = crate::present::render_scrub(&ordered, 80);
        assert!(ok_text.contains("scrubbed"));

        // Offline backup volume is skipped cleanly during scrub.
        fs::rename(&backup, backup.with_extension("off")).unwrap();
        let skipped = scrub(&config, None, true).unwrap();
        assert_eq!(skipped.skipped_offline, 1);
        assert_eq!(skipped.verified_copies, 1);
        assert_eq!(
            repair(&config, &plan_id, Some("backup"), None)
                .unwrap_err()
                .code,
            "volume_unavailable"
        );
        fs::rename(backup.with_extension("off"), &backup).unwrap();

        // Missing file in custody is detected by scrub as damaged and healed back.
        fs::remove_file(&damaged_file).unwrap();
        let missing = scrub(&config, None, true).unwrap();
        assert_eq!(missing.damaged_copies, 1);
        assert_eq!(
            repair(&config, &plan_id, None, None).unwrap().status,
            "repaired"
        );
        assert_eq!(fs::read(&damaged_file).unwrap(), b"0123456789abcdef");

        // Bundle mismatch check in verify_copy_dir.
        assert_eq!(
            verify_copy_dir(
                &primary.join(&rel),
                &"f".repeat(64),
                "example/model",
                "0123456789abcdef0123456789abcdef01234567"
            )
            .unwrap_err()
            .code,
            "bundle_identity_mismatch"
        );
        // Missing file and wrong size in verify_copy_dir.
        fs::remove_file(&damaged_file).unwrap();
        assert_eq!(
            verify_copy_dir(
                &primary.join(&rel),
                &plan_id,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567"
            )
            .unwrap_err()
            .code,
            "file_missing"
        );
        fs::write(&damaged_file, b"short").unwrap();
        assert_eq!(
            verify_copy_dir(
                &primary.join(&rel),
                &plan_id,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567"
            )
            .unwrap_err()
            .code,
            "hash_mismatch"
        );
        // Heal and confirm clean verification again.
        assert_eq!(
            repair(&config, &plan_id, None, None).unwrap().status,
            "repaired"
        );

        // inspect_only scrub succeeds without mutating verification_history.
        let mut ro_config = config.clone();
        ro_config.inspect_only = true;
        assert!(scrub(&ro_config, None, true).unwrap().ok);

        // validated_bundle_dir rejects traversal and absolute paths.
        assert_eq!(
            validated_bundle_dir(
                &primary,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567",
                "../../outside"
            )
            .unwrap_err()
            .code,
            "unsafe_vault_path"
        );
        assert_eq!(
            validated_bundle_dir(
                &primary,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567",
                "/tmp/outside"
            )
            .unwrap_err()
            .code,
            "unsafe_vault_path"
        );

        // Manifestless upstream-verified local-source adoption is healthy in scrub,
        // while a tampered bundle.json whose files differ from SQLite is flagged damaged.
        let bundle_path = primary.join(&rel).join(seal::BUNDLE_NAME);
        let orig_bundle = fs::read(&bundle_path).unwrap();
        fs::remove_file(&bundle_path).unwrap();
        let catalog = open_catalog(&config, false).unwrap();
        let orig_prov: String = catalog
            .db
            .query_row(
                "SELECT provenance FROM custody WHERE plan_id = ?1",
                [&plan_id],
                |r| r.get(0),
            )
            .unwrap();
        catalog
            .db
            .execute(
                "UPDATE custody SET provenance = ?1 WHERE plan_id = ?2",
                params![adoption::PROVENANCE_LOCAL_UPSTREAM, &plan_id],
            )
            .unwrap();
        drop(catalog);
        let adopted_scrub = scrub(&config, None, true).unwrap();
        assert!(
            adopted_scrub
                .entries
                .iter()
                .find(|e| e.copy_kind == "custody")
                .unwrap()
                .status
                == "verified"
        );
        let catalog = open_catalog(&config, false).unwrap();
        catalog
            .db
            .execute(
                "UPDATE custody SET provenance = ?1 WHERE plan_id = ?2",
                params![orig_prov, &plan_id],
            )
            .unwrap();
        drop(catalog);
        let mut tampered_bundle: serde_json::Value = serde_json::from_slice(&orig_bundle).unwrap();
        tampered_bundle["files"][0]["sha256"] = serde_json::json!("f".repeat(64));
        fs::write(&bundle_path, serde_json::to_vec(&tampered_bundle).unwrap()).unwrap();
        let tampered_scrub = scrub(&config, None, true).unwrap();
        assert_eq!(tampered_scrub.damaged_copies, 1);
        fs::write(&bundle_path, orig_bundle).unwrap();

        // Malformed/empty catalog manifest and non-regular target checks.
        assert_eq!(
            verify_copy_dir_with_manifest(
                &primary.join(&rel),
                &plan_id,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567",
                "custody",
                "",
                Some("not-json"),
                false,
            )
            .unwrap_err()
            .code,
            "invalid_manifest"
        );
        assert_eq!(
            verify_copy_dir_with_manifest(
                &primary.join(&rel),
                &plan_id,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567",
                "custody",
                "",
                Some("[]"),
                false,
            )
            .unwrap_err()
            .code,
            "invalid_manifest"
        );
        let non_reg_dir = backup.join("dir-target");
        fs::create_dir_all(&non_reg_dir).unwrap();
        assert_eq!(
            reject_non_regular_if_present(&non_reg_dir)
                .unwrap_err()
                .code,
            "unsafe_vault_path"
        );
        assert!(!reject_non_regular_if_present(&backup.join("absent")).unwrap());
        #[cfg(unix)]
        {
            let sym_bundle = backup.join("sym-bundle");
            std::os::unix::fs::symlink(&damaged_file, &sym_bundle).unwrap();
            assert_eq!(
                reject_non_regular_if_present(&sym_bundle).unwrap_err().code,
                "unsafe_vault_path"
            );
            let saved_bundle = fs::read(&bundle_path).unwrap();
            fs::remove_file(&bundle_path).unwrap();
            std::os::unix::fs::symlink(backup.join(&rel).join(seal::BUNDLE_NAME), &bundle_path)
                .unwrap();
            assert_eq!(
                verify_copy_dir_with_manifest(
                    &primary.join(&rel),
                    &plan_id,
                    "example/model",
                    "0123456789abcdef0123456789abcdef01234567",
                    "custody",
                    "",
                    None,
                    true,
                )
                .unwrap_err()
                .code,
                "unsafe_vault_path"
            );
            fs::remove_file(&bundle_path).unwrap();
            fs::write(&bundle_path, &saved_bundle).unwrap();
        }

        // Deleted target bundle manifest is restored atomically via atomic_write_bytes.
        fs::remove_file(&bundle_path).unwrap();
        let restored = repair(&config, &plan_id, Some("backup"), None).unwrap();
        assert_eq!(restored.status, "repaired");
        assert!(
            restored
                .repaired_files
                .contains(&seal::BUNDLE_NAME.to_owned())
        );
        assert!(bundle_path.is_file());
        // Stale partial file is cleared safely before atomic_write_bytes.
        let partial_b = adoption::partial_path(&bundle_path);
        fs::write(&partial_b, b"stale").unwrap();
        atomic_write_bytes(&bundle_path, &fs::read(&bundle_path).unwrap()).unwrap();
        assert!(!partial_b.exists());

        // Invalid repo_id inside valid_relative_dir check, modified bundle repair,
        // stale payload .partial cleanup, and SHA-512 mismatch detection.
        assert_eq!(
            validated_bundle_dir(
                &primary,
                "../bad",
                "0123456789abcdef0123456789abcdef01234567",
                "preserved/../bad/0123456789abcdef0123456789abcdef01234567"
            )
            .unwrap_err()
            .code,
            "unsafe_vault_path"
        );
        let orig_bundle_bytes = fs::read(&bundle_path).unwrap();
        let mut modified_bundle = orig_bundle_bytes.clone();
        modified_bundle.push(b'\n');
        fs::write(&bundle_path, &modified_bundle).unwrap();
        fs::remove_file(&damaged_file).unwrap();
        fs::write(adoption::partial_path(&damaged_file), b"stale-part").unwrap();
        let healed_mod = repair(&config, &plan_id, Some("backup"), None).unwrap();
        assert_eq!(healed_mod.status, "repaired");
        assert!(
            healed_mod
                .repaired_files
                .contains(&seal::BUNDLE_NAME.to_owned())
        );
        assert_eq!(fs::read(&bundle_path).unwrap(), orig_bundle_bytes);
        assert!(!adoption::partial_path(&damaged_file).exists());
        let mut bad_sha512: serde_json::Value = serde_json::from_slice(&orig_bundle_bytes).unwrap();
        bad_sha512["files"][0]["sha512"] = serde_json::json!("0".repeat(128));
        fs::write(&bundle_path, serde_json::to_vec(&bad_sha512).unwrap()).unwrap();
        assert_eq!(
            verify_copy_dir(
                &primary.join(&rel),
                &plan_id,
                "example/model",
                "0123456789abcdef0123456789abcdef01234567"
            )
            .unwrap_err()
            .code,
            "hash_mismatch"
        );
        fs::write(&bundle_path, &orig_bundle_bytes).unwrap();
        assert_eq!(
            verify_copy_dir(
                &primary.join(&rel),
                &plan_id,
                "other/model",
                "0123456789abcdef0123456789abcdef01234567"
            )
            .unwrap_err()
            .code,
            "bundle_identity_mismatch"
        );
        assert_eq!(
            verify_copy_dir(
                &primary.join(&rel),
                &plan_id,
                "example/model",
                "fedcba9876543210fedcba9876543210fedcba98"
            )
            .unwrap_err()
            .code,
            "bundle_identity_mismatch"
        );
    }
}
