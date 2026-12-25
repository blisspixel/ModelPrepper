//! Copy or move a local folder that matches a pending, upstream-resolved review.
use super::{
    check_path, db, io, open_catalog, report,
    review::{Decision, load},
};
use crate::{
    Config, Error, Result,
    integrity::hash_exact,
    inventory::{EvidenceStatus, HashAlgorithm, SourceFile},
    verify::{self, Verification},
};
use serde::Serialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const PROVENANCE_LOCAL_UPSTREAM: &str = "upstream-verified (local source)";

#[derive(Debug, Serialize)]
pub struct Adoption {
    pub schema_version: u32,
    pub status: &'static str,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: &'static str,
    pub path: PathBuf,
    pub moved: bool,
    pub file_count: usize,
    pub size_bytes: u64,
    pub license_id: String,
    pub excluded: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub deduplicated_files: usize,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub deduplicated_bytes: u64,
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug)]
pub enum Outcome {
    Recorded(Adoption),
    Mismatch(Verification),
}

pub fn adopt(
    config: &Config,
    plan_id: &str,
    source: &Path,
    move_source: bool,
    progress: &mut dyn FnMut(&str, &str, u64, u64),
) -> Result<Outcome> {
    adopt_with_dedup(config, plan_id, source, move_source, false, progress)
}

/// Adopt a matched local folder, optionally cloning identical verified files
/// from existing custody bundles on the same volume via `std::io::copy`.
pub fn adopt_with_dedup(
    config: &Config,
    plan_id: &str,
    source: &Path,
    move_source: bool,
    dedup_same_volume: bool,
    progress: &mut dyn FnMut(&str, &str, u64, u64),
) -> Result<Outcome> {
    adopt_selection_with_dedup(
        config,
        plan_id,
        source,
        move_source,
        progress,
        None,
        None,
        dedup_same_volume,
    )
}

#[cfg(test)]
pub(crate) fn adopt_stopping(
    config: &Config,
    plan_id: &str,
    source: &Path,
    move_source: bool,
    progress: &mut dyn FnMut(&str, &str, u64, u64),
    stop_after_files: Option<usize>,
) -> Result<Outcome> {
    adopt_selection(
        config,
        plan_id,
        source,
        move_source,
        progress,
        stop_after_files,
        None,
    )
}

/// Hash a local folder against a saved review without staging files or contacting the publisher.
pub fn verify_local(config: &Config, plan_id: &str, source: &Path) -> Result<Verification> {
    verify_local_with_progress(config, plan_id, source, |_, _| {})
}

/// Report bytes read for the current selected file, without exposing local paths.
pub fn verify_local_with_progress(
    config: &Config,
    plan_id: &str,
    source: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<Verification> {
    let source = checked_source(config, source)?;
    let proposal = super::show_proposal(config, plan_id)?;
    let review = &proposal.review;
    let admit = |file: &SourceFile| {
        review
            .selected_files
            .iter()
            .any(|selected| selected.path == file.path)
    };
    let verified =
        verify::verify_selection(&review.inventory, &source, &admit, &mut |_, done, total| {
            progress(done, total)
        })?;
    if verified.ok {
        verify::require_weight(&review.inventory, &verified)?;
    }
    Ok(verified)
}

/// Copy only the exact set confirmed after a local check, including on retries.
pub fn copy_local(
    config: &Config,
    plan_id: &str,
    source: &Path,
    selected: &[String],
) -> Result<Outcome> {
    copy_local_with_progress(config, plan_id, source, selected, |_, _, _| {})
}

/// Observe each file during the same selection-bound, copy-only workflow.
pub fn copy_local_with_progress(
    config: &Config,
    plan_id: &str,
    source: &Path,
    selected: &[String],
    mut progress: impl FnMut(&str, u64, u64),
) -> Result<Outcome> {
    adopt_selection(
        config,
        plan_id,
        source,
        false,
        &mut |phase, _, done, total| progress(phase, done, total),
        None,
        Some(selected),
    )
}

fn adopt_selection(
    config: &Config,
    plan_id: &str,
    source: &Path,
    move_source: bool,
    progress: &mut dyn FnMut(&str, &str, u64, u64),
    stop_after_files: Option<usize>,
    expected: Option<&[String]>,
) -> Result<Outcome> {
    adopt_selection_with_dedup(
        config,
        plan_id,
        source,
        move_source,
        progress,
        stop_after_files,
        expected,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn adopt_selection_with_dedup(
    config: &Config,
    plan_id: &str,
    source: &Path,
    move_source: bool,
    progress: &mut dyn FnMut(&str, &str, u64, u64),
    stop_after_files: Option<usize>,
    expected: Option<&[String]>,
    dedup_same_volume: bool,
) -> Result<Outcome> {
    let require_selection = |verified: &Verification| {
        if expected.is_some_and(|paths| paths != verified.selected) {
            return Err(Error::new(
                "selection_changed",
                "The matching files changed. Check the source folder again before copying.",
            ));
        }
        Ok(())
    };
    let catalog = open_catalog(config, false)?;
    let proposal = load(&catalog, config, plan_id)?;
    if proposal.decision == Decision::Rejected {
        return Err(Error::new(
            "proposal_rejected",
            "this source review was rejected; propose it again to adopt a local copy",
        ));
    }
    let inventory = proposal.review.inventory.clone();
    let evidence = proposal.review.evidence.clone();
    // Adoption copies exactly the files this review's plan would fetch. Pickle
    // weights, repository code, and other unselected files are never opened.
    let planned = proposal.review.selected_files.clone();
    let admit = |file: &SourceFile| planned.iter().any(|chosen| chosen.path == file.path);
    if inventory.license.status != EvidenceStatus::Matched || inventory.license.paths.is_empty() {
        return Err(Error::new(
            "license_needs_review",
            "adoption cannot use a resolved commit that lacks matched license evidence",
        ));
    }
    if !inventory.complete {
        return Err(Error::new(
            "incomplete_inventory",
            "adoption needs the complete resolved inventory",
        ));
    }
    let status = report(&catalog, config)?;
    let volume = status
        .volumes
        .iter()
        .find(|volume| volume.volume_id == proposal.review.volume_id)
        .ok_or_else(|| Error::new("invalid_proposal", "review volume is not in this vault"))?;
    if volume.state != "mounted" {
        return Err(Error::new(
            "volume_unavailable",
            "connect the configured destination disk with its original identity",
        ));
    }
    crate::filesystem::admit(&volume.path, crate::filesystem::Purpose::Payload)?;
    let check_destination = || volume.require_identity(&status.vault_id);
    let volume_path = fs::canonicalize(&volume.path).map_err(io)?;
    let volume_label = volume.label.clone();
    let repo = inventory.source.repo_id.clone();
    let revision = inventory.source.resolved_revision.clone();
    let legacy = relative_dir(&repo, &revision);
    let staging_root = volume_path.join(".modelprepper-adopt");
    let staging = staging_root.join(plan_id);
    let journal = staging_root.join(format!("{plan_id}.json"));
    // create_dir_all and rename follow a directory junction. Reject one at
    // preserved or the staging directory before either call can leave the volume.
    check_path(&volume_path.join(&legacy))?;
    check_path(&staging)?;
    check_path(&journal)?;
    let source = checked_source(config, source)?;

    // A move retry can start after some source files were already removed.
    // Only an existing custody row can select the legacy revision directory.
    let previous = super::restore::load_custody(&catalog, plan_id)?;
    let conflict = || {
        Error::new(
            "destination_conflict",
            "the destination does not match this local adoption",
        )
    };
    let selection_path = |report: &Verification| {
        let paths: Vec<_> = report.selected.iter().map(String::as_str).collect();
        selection_relative_dir(&repo, &revision, &selection_id(&inventory.layout, &paths))
    };
    let (relative, fresh) = if let Some(row) = &previous {
        let relative = &row.relative;
        if row.provenance != PROVENANCE_LOCAL_UPSTREAM
            || row.volume_label != volume_label
            || row.repo != repo
            || row.revision != revision
            || !valid_relative_dir(&repo, &revision, relative)
        {
            return Err(conflict());
        }
        if expected.is_some() {
            let current = verify::verify_selection(&inventory, &source, &admit, &mut |_, _, _| {})?;
            if !current.ok {
                return Ok(Outcome::Mismatch(current));
            }
            require_selection(&current)?;
        }
        (relative.clone(), None)
    } else {
        let planned_paths: Vec<&str> = planned.iter().map(|file| file.path.as_str()).collect();
        if let Some(held) = preserved_as(
            &catalog,
            &config_volumes(config),
            &repo,
            &revision,
            &planned_paths,
        )? && held != plan_id
        {
            return Err(Error::new(
                "already_preserved",
                format!(
                    "this commit and file set is already preserved under plan {held}; nothing to adopt"
                ),
            ));
        }
        for item in &evidence {
            let mismatch = || {
                Error::new(
                    "evidence_mismatch",
                    format!("{} does not match captured license evidence", item.path),
                )
            };
            let size = item.text.len() as u64;
            let meta = verify::metadata_nofollow(&source, &item.path)?.ok_or_else(mismatch)?;
            if !meta.is_file() || meta.len() != size {
                return Err(mismatch());
            }
            let input =
                File::open(verify::local_path(&source, &item.path)).map_err(|_| mismatch())?;
            let hashed =
                hash_exact(input, size, HashAlgorithm::Sha256, |_| {}).map_err(|_| mismatch())?;
            if hashed.sha256 != item.sha256 {
                return Err(Error::new(
                    "evidence_mismatch",
                    format!("{} does not match captured license evidence", item.path),
                ));
            }
        }

        let verification = {
            let mut verifying = |path: &str, done, total| progress("verifying", path, done, total);
            verify::verify_selection(&inventory, &source, &admit, &mut verifying)?
        };
        check_destination()?;
        if !verification.ok {
            rollback(&staging, &journal);
            return Ok(Outcome::Mismatch(verification));
        }
        verify::require_weight(&inventory, &verification)
            .inspect_err(|_| rollback(&staging, &journal))?;
        require_selection(&verification)?;
        (selection_path(&verification), Some(verification))
    };
    let published = volume_path.join(&relative);
    check_path(&published)?;
    let published_exists = match fs::symlink_metadata(&published) {
        Ok(meta) => {
            if super::is_link_or_reparse(&meta) || !meta.is_dir() {
                return Err(conflict());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(io(error)),
    };
    if published_exists {
        let mut verifying = |path: &str, done, total| progress("verifying", path, done, total);
        let check = verify::verify_selection(&inventory, &published, &admit, &mut verifying)?;
        if !check.ok {
            return Err(Error::new(
                "destination_conflict",
                format!(
                    "published copy does not match the resolved commit: {}",
                    check.message
                ),
            ));
        }
        verify::require_weight(&inventory, &check)?;
        require_selection(&check)?;
        if let Some(verified) = &fresh
            && (check.files.iter().any(|f| f.status == "extra")
                || verified.selected != check.selected)
        {
            return Err(conflict());
        }
        let chosen = verify::selected_sources(&inventory, &check)?;
        let manifest = manifest_from_tree(&published, &chosen)?;
        check_destination()?;
        match previous {
            Some(row) if row.manifest != manifest => {
                return Err(Error::new(
                    "destination_conflict",
                    "published copy does not match its recorded custody manifest",
                ));
            }
            Some(_) if relative != legacy && selection_path(&check) != relative => {
                return Err(conflict());
            }
            Some(_) => {}
            None => {
                let owner_exists: bool = catalog
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM custody WHERE volume_label=?1 AND relative_dir=?2 AND plan_id!=?3)",
                        rusqlite::params![&volume_label, &relative, plan_id],
                        |row| row.get(0),
                    )
                    .map_err(db)?;
                if owner_exists {
                    return Err(conflict());
                }
                record(
                    &catalog,
                    plan_id,
                    &repo,
                    &revision,
                    &volume_label,
                    &relative,
                    &manifest,
                )?;
            }
        }
        let _ = fs::remove_dir_all(&staging);
        let _ = fs::remove_file(&journal);
        if move_source {
            check_destination()?;
            remove_sources(&source, &published, &chosen)?;
        }
        return Ok(recorded(
            &repo,
            &revision,
            published,
            move_source,
            &chosen,
            &check.excluded,
            &inventory.license.license_id,
        ));
    }

    let verification = fresh.ok_or_else(conflict)?;
    let chosen = verify::selected_sources(&inventory, &verification)?;
    super::seal::check_bundle_paths(chosen.iter().map(|file| file.path.as_str()))?;
    let size = chosen
        .iter()
        .try_fold(0_u64, |total, file| total.checked_add(file.size_bytes))
        .ok_or_else(|| Error::new("size_overflow", "adoption size exceeds u64 capacity"))?;
    super::restore::check_volume_budget(&catalog, config, &volume_label, plan_id, size)?;
    let excluded = verification.excluded.clone();

    let donors = if dedup_same_volume {
        same_volume_donors(&catalog, &volume_label, &volume_path)
    } else {
        std::collections::BTreeMap::new()
    };
    let mut deduplicated_files = 0usize;
    let mut deduplicated_bytes = 0u64;
    if let Err(error) = {
        let mut copying = |path: &str, done, total| progress("copying", path, done, total);
        stage_files(
            &staging,
            &journal,
            plan_id,
            &chosen,
            stop_after_files,
            |file| {
                check_destination()?;
                let donor = file
                    .upstream_hash
                    .as_ref()
                    .filter(|h| h.algorithm == HashAlgorithm::Sha256)
                    .and_then(|h| donors.get(&(file.size_bytes, h.value.clone())));
                if let Some(donor_path) = donor
                    && copy_one_from_path(
                        donor_path,
                        &staging,
                        file,
                        config.storage.min_free_bytes,
                        &mut copying,
                    )
                    .is_ok()
                {
                    deduplicated_files += 1;
                    deduplicated_bytes = deduplicated_bytes.saturating_add(file.size_bytes);
                    return Ok(());
                }
                copy_one(
                    &source,
                    &staging,
                    file,
                    config.storage.min_free_bytes,
                    &mut copying,
                )
            },
        )
    } {
        if error.code != "adopt_interrupted" && check_destination().is_ok() {
            rollback(&staging, &journal);
        }
        return Err(error);
    }
    let staged = {
        let mut reverifying = |path: &str, done, total| progress("re-verifying", path, done, total);
        verify::verify_selection(&inventory, &staging, &admit, &mut reverifying)?
    };
    check_destination()?;
    if !staged.ok {
        rollback(&staging, &journal);
        return Ok(Outcome::Mismatch(staged));
    }
    let staged_chosen = verify::selected_sources(&inventory, &staged)?;
    if staged_chosen.len() != chosen.len()
        || staged_chosen
            .iter()
            .zip(&chosen)
            .any(|(left, right)| left.path != right.path)
    {
        rollback(&staging, &journal);
        return Err(Error::new(
            "selection_changed",
            "the verified file set changed before publication",
        ));
    }
    // A leftover partial is an extra. Publishing the staging directory would
    // keep it. Regular extras are removed; a link is left in place and rejected.
    discard_staging_extras(&staging, &staged)?;
    if let Some(parent) = published.parent() {
        super::create_dir_all_synced(&volume_path, parent)?;
    }
    fs::rename(&staging, &published).map_err(io)?;
    if let Some(parent) = staging.parent() {
        sync_dir(parent)?;
    }
    if let Some(parent) = published.parent() {
        sync_dir(parent)?;
    }
    // The published tree is already durable. A later read failure must not delete it.
    progress("recording", "catalog", 1, 1);
    let manifest = manifest_from_tree(&published, &chosen)?;
    check_destination()?;
    record(
        &catalog,
        plan_id,
        &repo,
        &revision,
        &volume_label,
        &relative,
        &manifest,
    )?;
    let _ = fs::remove_file(&journal);
    if move_source {
        check_destination()?;
        remove_sources(&source, &published, &chosen)?;
    }
    let mut outcome = recorded(
        &repo,
        &revision,
        published,
        move_source,
        &chosen,
        &excluded,
        &inventory.license.license_id,
    );
    if let Outcome::Recorded(ref mut adoption) = outcome {
        adoption.deduplicated_files = deduplicated_files;
        adoption.deduplicated_bytes = deduplicated_bytes;
    }
    Ok(outcome)
}

fn recorded(
    repo: &str,
    revision: &str,
    path: PathBuf,
    moved: bool,
    files: &[SourceFile],
    excluded: &[String],
    license_id: &str,
) -> Outcome {
    Outcome::Recorded(Adoption {
        schema_version: 1,
        status: "adopted",
        repo_id: repo.to_owned(),
        resolved_revision: revision.to_owned(),
        provenance: PROVENANCE_LOCAL_UPSTREAM,
        path,
        moved,
        file_count: files.len(),
        size_bytes: files
            .iter()
            .fold(0_u64, |sum, file| sum.saturating_add(file.size_bytes)),
        license_id: license_id.to_owned(),
        excluded: excluded.to_vec(),
        deduplicated_files: 0,
        deduplicated_bytes: 0,
    })
}

fn stage_files(
    staging: &Path,
    journal: &Path,
    plan_id: &str,
    files: &[SourceFile],
    stop_after_files: Option<usize>,
    mut copy: impl FnMut(&SourceFile) -> Result<()>,
) -> Result<()> {
    if let Some(parent) = staging.parent() {
        fs::create_dir_all(parent).map_err(io)?;
        super::create_dir_all_synced(parent, staging)?;
    } else {
        fs::create_dir_all(staging).map_err(io)?;
    }
    let mut done = Vec::new();
    for (index, file) in files.iter().enumerate() {
        if stop_after_files == Some(index) {
            write_journal(journal, plan_id, &done)?;
            return Err(Error::new(
                "adopt_interrupted",
                "stopped before publication",
            ));
        }
        copy(file)?;
        done.push(file.path.clone());
        write_journal(journal, plan_id, &done)?;
    }
    Ok(())
}

fn copy_one(
    source: &Path,
    staging: &Path,
    file: &SourceFile,
    min_free_bytes: u64,
    progress: &mut dyn FnMut(&str, u64, u64),
) -> Result<()> {
    verify::metadata_nofollow(source, &file.path)?;
    verify::metadata_nofollow(staging, &file.path)?;
    let from = verify::local_path(source, &file.path);
    let to = verify::local_path(staging, &file.path);
    if let Some(parent) = to.parent() {
        super::create_dir_all_synced(staging, parent)?;
    }
    if matched_sha256(&to, file)?.is_some() {
        progress(&file.path, file.size_bytes, file.size_bytes);
        return Ok(());
    }
    for candidate in [&to, &partial_path(&to)] {
        match fs::symlink_metadata(candidate) {
            Ok(meta) => {
                if super::is_link_or_reparse(&meta) || !meta.is_file() {
                    return Err(Error::new(
                        "unsafe_vault_path",
                        "staging destination cannot replace a link or directory",
                    ));
                }
                fs::remove_file(candidate).map_err(io)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io(error)),
        }
    }
    let partial = partial_path(&to);
    super::seal::reservation_fits(
        fs4::available_space(staging).map_err(io)?,
        file.size_bytes,
        min_free_bytes,
    )?;
    let mut input = File::open(&from)
        .map_err(|error| Error::new("input_read_failed", format!("{}: {error}", file.path)))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(io)?;
    // Use std::io::copy so Linux kernels apply copy_file_range / CoW reflinks
    // automatically while keeping independent inodes between source and staging.
    let copied = match std::io::copy(
        &mut (&mut input).take(file.size_bytes.saturating_add(1)),
        &mut output,
    ) {
        Ok(n) => n,
        Err(error) => {
            drop(output);
            let _ = fs::remove_file(&partial);
            return Err(io(error));
        }
    };
    if copied != file.size_bytes {
        drop(output);
        let _ = fs::remove_file(&partial);
        return Err(Error::new(
            "size_mismatch",
            format!("{} size_mismatch", file.path),
        ));
    }
    progress(&file.path, copied, file.size_bytes);
    if let Err(error) = output.sync_all() {
        drop(output);
        let _ = fs::remove_file(&partial);
        return Err(io(error));
    }
    drop(output);
    fs::rename(&partial, &to).map_err(io)?;
    if let Some(parent) = to.parent() {
        sync_dir(parent)?;
    }
    if matched_sha256(&to, file)?.is_none() {
        let _ = fs::remove_file(&to);
        return Err(Error::new(
            "hash_mismatch",
            format!("{} hash_mismatch", file.path),
        ));
    }
    Ok(())
}

fn same_volume_donors(
    catalog: &super::Catalog,
    volume_label: &str,
    volume_path: &Path,
) -> std::collections::BTreeMap<(u64, String), PathBuf> {
    let mut map = std::collections::BTreeMap::new();
    let Ok(mut stmt) = catalog.db.prepare(
        "SELECT repo_id, resolved_revision, relative_dir, manifest FROM custody WHERE volume_label = ?1 ORDER BY plan_id",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([volume_label], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (repo_id, revision, rel, manifest) = row;
        let Ok(dir) = super::scrub::validated_bundle_dir(volume_path, &repo_id, &revision, &rel)
        else {
            continue;
        };
        let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&manifest) else {
            continue;
        };
        for entry in entries {
            let (Some(path), Some(size), Some(sha)) = (
                entry.get("path").and_then(serde_json::Value::as_str),
                entry.get("size_bytes").and_then(serde_json::Value::as_u64),
                entry.get("sha256").and_then(serde_json::Value::as_str),
            ) else {
                continue;
            };
            if crate::validation::validate_file_path(path).is_err() {
                continue;
            }
            let donor = verify::local_path(&dir, path);
            if super::check_path(&donor).is_err() {
                continue;
            }
            map.entry((size, sha.to_owned())).or_insert(donor);
        }
    }
    map
}

fn copy_one_from_path(
    donor_path: &Path,
    staging: &Path,
    file: &SourceFile,
    min_free_bytes: u64,
    progress: &mut dyn FnMut(&str, u64, u64),
) -> Result<()> {
    super::check_path(donor_path)?;
    if matched_sha256(donor_path, file)?.is_none() {
        return Err(Error::new("hash_mismatch", "donor digest mismatch"));
    }
    verify::metadata_nofollow(staging, &file.path)?;
    let to = verify::local_path(staging, &file.path);
    if let Some(parent) = to.parent() {
        super::create_dir_all_synced(staging, parent)?;
    }
    if let Ok(meta) = fs::symlink_metadata(&to) {
        if super::is_link_or_reparse(&meta) || !meta.is_file() {
            return Err(Error::new(
                "unsafe_vault_path",
                "staging target must not be a symlink, reparse point, or directory",
            ));
        }
        if matched_sha256(&to, file)?.is_some() {
            progress(&file.path, file.size_bytes, file.size_bytes);
            return Ok(());
        }
    }
    let partial = partial_path(&to);
    super::check_path(&partial)?;
    if let Ok(meta) = fs::symlink_metadata(&partial) {
        if super::is_link_or_reparse(&meta) || !meta.is_file() {
            return Err(Error::new(
                "unsafe_vault_path",
                "partial staging path must not be a symlink, reparse point, or directory",
            ));
        }
        fs::remove_file(&partial).map_err(io)?;
    }
    super::seal::reservation_fits(
        fs4::available_space(staging).map_err(io)?,
        file.size_bytes,
        min_free_bytes,
    )?;
    let input = File::open(donor_path).map_err(io)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(io)?;
    let copied = match std::io::copy(
        &mut input.take(file.size_bytes.saturating_add(1)),
        &mut output,
    ) {
        Ok(n) => n,
        Err(e) => {
            drop(output);
            let _ = fs::remove_file(&partial);
            return Err(io(e));
        }
    };
    if copied != file.size_bytes {
        drop(output);
        let _ = fs::remove_file(&partial);
        return Err(Error::new("size_mismatch", "donor size changed"));
    }
    if let Err(e) = output.sync_all() {
        drop(output);
        let _ = fs::remove_file(&partial);
        return Err(io(e));
    }
    drop(output);
    if let Err(e) = fs::rename(&partial, &to) {
        let _ = fs::remove_file(&partial);
        return Err(io(e));
    }
    if let Some(parent) = to.parent() {
        sync_dir(parent)?;
    }
    if matched_sha256(&to, file)?.is_none() {
        let _ = fs::remove_file(&to);
        return Err(Error::new("hash_mismatch", "copied donor digest mismatch"));
    }
    progress(&file.path, file.size_bytes, file.size_bytes);
    Ok(())
}

/// Hash check that never deletes. Publication uses this so a bad read cannot erase a sealed copy.
pub(crate) fn matched_sha256(path: &Path, file: &SourceFile) -> Result<Option<String>> {
    Ok(matched_digests(path, file)?.map(|(sha256, _)| sha256))
}

pub(crate) fn matched_digests(path: &Path, file: &SourceFile) -> Result<Option<(String, String)>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(error)),
    };
    if super::is_link_or_reparse(&meta) || !meta.is_file() || meta.len() != file.size_bytes {
        return Ok(None);
    }
    let expected = file.upstream_hash.as_ref().ok_or_else(|| {
        Error::new(
            "missing_hash",
            format!("{} has no upstream identity", file.path),
        )
    })?;
    let hashed = match hash_exact(
        File::open(path).map_err(io)?,
        file.size_bytes,
        expected.algorithm,
        |_| {},
    ) {
        Ok(hashed) => hashed,
        Err(error) if error.code == "size_mismatch" => return Ok(None),
        Err(error) => return Err(error),
    };
    let actual = match expected.algorithm {
        HashAlgorithm::Sha256 => hashed.sha256.clone(),
        HashAlgorithm::GitSha1 => hashed
            .git_sha1
            .expect("git_sha1 computed for git_sha1 identity"),
    };
    if actual != expected.value {
        return Ok(None);
    }
    Ok(Some((hashed.sha256, hashed.sha512)))
}

pub(crate) fn manifest_from_tree(root: &Path, files: &[SourceFile]) -> Result<String> {
    let mut entries = Vec::new();
    for file in files {
        // Refuse a directory symlink before the hash. The final component check cannot see it.
        verify::metadata_nofollow(root, &file.path)?;
        let sha256 = matched_sha256(&verify::local_path(root, &file.path), file)?
            .ok_or_else(|| Error::new("hash_mismatch", format!("{} hash_mismatch", file.path)))?;
        entries.push(serde_json::json!({
            "path": file.path,
            "sha256": sha256,
            "size_bytes": file.size_bytes,
        }));
    }
    serde_json::to_string(&entries).map_err(|error| Error::new("output_failed", error.to_string()))
}

/// The plan id of an upstream-verified custody record, on a volume this config
/// still names, that holds exactly this file set of this repository commit.
/// A `local-baseline` import or a bundle without recorded provenance never
/// counts: its labels are not an upstream pin. A commit pins each file's bytes, so a review that
/// differs only in policy (for example a raised quota) is the same content.
/// Labels of the volumes this config names.
pub(crate) fn config_volumes(config: &crate::Config) -> Vec<&str> {
    config
        .volumes
        .iter()
        .map(|volume| volume.label.as_str())
        .collect()
}

pub(crate) fn preserved_as(
    catalog: &super::Catalog,
    volumes: &[&str],
    repo: &str,
    revision: &str,
    paths: &[&str],
) -> Result<Option<String>> {
    let mut statement = catalog
        .db
        .prepare("SELECT plan_id, manifest, provenance, volume_label FROM custody WHERE LOWER(repo_id)=LOWER(?1) AND resolved_revision=?2 ORDER BY plan_id")
        .map_err(super::db)?;
    let rows = statement
        .query_map(rusqlite::params![repo, revision], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(super::db)?;
    for row in rows {
        let (plan_id, manifest, provenance, volume) = row.map_err(super::db)?;
        if !matches!(
            provenance.as_str(),
            PROVENANCE_LOCAL_UPSTREAM | super::seal::PROVENANCE_RANGED_HTTPS
        ) || !volumes.contains(&volume.as_str())
        {
            continue;
        }
        let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&manifest) else {
            continue;
        };
        let held: std::collections::BTreeSet<&str> = entries
            .iter()
            .filter_map(|entry| entry.get("path").and_then(serde_json::Value::as_str))
            .collect();
        let wanted: std::collections::BTreeSet<&str> = paths.iter().copied().collect();
        // The same selection only: a different file set of one commit is its own copy.
        if !wanted.is_empty() && wanted == held {
            return Ok(Some(plan_id));
        }
    }
    Ok(None)
}

pub(crate) fn recorded_manifest(catalog: &super::Catalog, plan_id: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    catalog
        .db
        .query_row(
            "SELECT manifest FROM custody WHERE plan_id = ?1",
            [plan_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db)
}

fn discard_staging_extras(staging: &Path, report: &Verification) -> Result<()> {
    for file in &report.files {
        if file.status != "extra" {
            continue;
        }
        let Some(meta) = verify::metadata_nofollow(staging, &file.path)? else {
            return Err(Error::new(
                "unsafe_path",
                format!("{} is not a regular staging file", file.path),
            ));
        };
        if !meta.is_file() {
            return Err(Error::new(
                "unsafe_path",
                format!("{} is not a regular staging file", file.path),
            ));
        }
        let file_path = verify::local_path(staging, &file.path);
        let mut parent = file_path.parent();
        fs::remove_file(&file_path).map_err(io)?;
        while let Some(dir) = parent {
            if dir == staging {
                break;
            }
            if fs::remove_dir(dir).is_err() {
                break;
            }
            parent = dir.parent();
        }
    }
    Ok(())
}

pub(crate) struct CustodyRecord<'a> {
    pub plan_id: &'a str,
    pub repo: &'a str,
    pub revision: &'a str,
    pub provenance: &'a str,
    pub volume_label: &'a str,
    pub relative: &'a str,
    pub manifest: &'a str,
}

fn record(
    catalog: &super::Catalog,
    plan_id: &str,
    repo: &str,
    revision: &str,
    volume_label: &str,
    relative: &str,
    manifest: &str,
) -> Result<()> {
    record_custody(
        catalog,
        &CustodyRecord {
            plan_id,
            repo,
            revision,
            provenance: PROVENANCE_LOCAL_UPSTREAM,
            volume_label,
            relative,
            manifest,
        },
    )
}

pub(crate) fn record_custody(catalog: &super::Catalog, record: &CustodyRecord<'_>) -> Result<()> {
    catalog
        .db
        .execute(
            "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(plan_id) DO NOTHING",
            rusqlite::params![
                record.plan_id,
                record.repo,
                record.revision,
                record.provenance,
                record.volume_label,
                record.relative,
                record.manifest
            ],
        )
        .map_err(db)?;
    Ok(())
}

pub(crate) fn checked_source(config: &Config, source: &Path) -> Result<PathBuf> {
    let meta = fs::symlink_metadata(source)
        .map_err(|error| Error::new("path_not_found", format!("{}: {error}", source.display())))?;
    if super::is_link_or_reparse(&meta) || !meta.is_dir() {
        return Err(Error::new(
            "unsafe_path",
            "local source must be a real directory",
        ));
    }
    check_path(source)?;
    let source = fs::canonicalize(source)
        .map_err(|error| Error::new("path_not_found", format!("{}: {error}", source.display())))?;
    check_path(&source)?;
    for managed in
        std::iter::once(&config.catalog_path).chain(config.volumes.iter().map(|v| &v.path))
    {
        // Offline volumes still reserve their configured paths. A missing path
        // cannot be canonicalized, so compare it in the form the config stores.
        let managed = match fs::canonicalize(managed) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => managed.clone(),
            Err(error) => return Err(io(error)),
        };
        if crate::config::paths_overlap(&source, &managed) {
            return Err(Error::new(
                "overlapping_vault_paths",
                "local source must be outside the catalog and every vault volume",
            ));
        }
    }
    Ok(source)
}

fn removable(source: &Path, published: &Path, file: &SourceFile) -> Result<bool> {
    if verify::metadata_nofollow(source, &file.path)?.is_none() {
        return Ok(false); // A prior successful cleanup may have removed this entry.
    }
    // Check the source last so a potentially large destination read does not
    // separate source verification from removal.
    if verify::file_status(published, file, &mut |_, _, _| {})? != "match"
        || verify::file_status(source, file, &mut |_, _, _| {})? != "match"
    {
        return Err(Error::new(
            "source_remove_failed",
            format!(
                "{} must match its preserved upstream copy before removal",
                file.path
            ),
        ));
    }
    Ok(true)
}

fn remove_sources(source: &Path, published: &Path, files: &[SourceFile]) -> Result<()> {
    // Preflight every remaining file before deleting any; preserve partial retries.
    for file in files {
        removable(source, published, file)?;
    }
    for file in files {
        if removable(source, published, file)? {
            let path = verify::local_path(source, &file.path);
            fs::remove_file(&path).map_err(|error| {
                Error::new("source_remove_failed", format!("{}: {error}", file.path))
            })?;
        }
    }
    Ok(())
}

fn write_journal(path: &Path, plan_id: &str, files: &[String]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io)?;
    }
    let body = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "plan_id": plan_id,
        "files": files,
    }))
    .map_err(|error| Error::new("output_failed", error.to_string()))?;
    let temporary = path.with_extension("tmp");
    check_path(&temporary)?;
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io(error)),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(io)?;
    if let Err(error) = file.write_all(&body).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(io(error));
    }
    drop(file);
    fs::rename(&temporary, path).map_err(io)?;
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

fn rollback(staging: &Path, journal: &Path) {
    let _ = fs::remove_dir_all(staging);
    let _ = fs::remove_file(journal);
}

pub(crate) fn selection_id(profile: &str, paths: &[&str]) -> String {
    let mut sorted = paths.to_vec();
    sorted.sort_unstable();
    let bytes = serde_json::to_vec(&("modelprepper.selection.v1", profile, sorted))
        .expect("selection identity serializes");
    crate::plan::digest(&bytes)[..16].to_owned()
}

pub(crate) fn selection_publish_dir(
    volume: &Path,
    repo: &str,
    revision: &str,
    selection: &str,
) -> PathBuf {
    publish_dir(volume, repo, revision).join(selection)
}

pub(crate) fn selection_relative_dir(repo: &str, revision: &str, selection: &str) -> String {
    format!("preserved/{repo}/{revision}/{selection}")
}

pub(crate) fn valid_relative_dir(repo: &str, revision: &str, relative: &str) -> bool {
    let legacy = relative_dir(repo, revision);
    if relative == legacy {
        return true;
    }
    let Some(tail) = relative.strip_prefix(&format!("{legacy}/")) else {
        return false;
    };
    !tail.contains('/') && crate::validation::validate_hex(tail, 16).is_ok()
}

pub(crate) fn publish_dir(volume: &Path, repo: &str, revision: &str) -> PathBuf {
    let mut path = volume.join("preserved");
    for part in repo.split('/') {
        path.push(part);
    }
    path.push(revision);
    path
}

pub(crate) fn relative_dir(repo: &str, revision: &str) -> String {
    format!("preserved/{repo}/{revision}")
}

pub(crate) fn partial_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}.partial"))
}

pub(crate) fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path).map_err(io)?.sync_all().map_err(io)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
#[path = "tests/adopt.rs"]
mod tests;
