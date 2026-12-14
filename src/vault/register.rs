//! Register one additional payload volume, preserving the existing policy and config text.
use super::{
    Catalog, Config, Error, Identity, MARKER, Purpose, Result, WriterLock, check_path, db,
    filesystem, fs, identities, io, locate, only_entries, open_catalog, read_identity,
    setup::folder_identity, sync_directory,
};
use crate::{cli::read_text, config::paths_overlap, plan::digest};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct VolumeRegistration {
    pub schema_version: u32,
    pub status: &'static str,
    pub vault_id: String,
    pub config: PathBuf,
    pub label: String,
    pub path: PathBuf,
    pub shared_with: Vec<String>,
    pub available_bytes: u64,
    pub reserve_bytes: u64,
    pub confirmation: String,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

fn changed() -> Error {
    Error::new(
        "registration_changed",
        "The folder, vault or configuration changed. Preview the backup disk again.",
    )
}

// Coordinate config replacement with registration without creating a catalog on
// machines that are only preparing a config file.
pub(crate) fn lock_settings(config: &Config, path: &Path) -> Result<Option<WriterLock>> {
    let lock = locate(config, path)?.catalog_path.join("writer.lock");
    check_path(&lock)?;
    if !lock.try_exists().map_err(io)? {
        return Ok(None);
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)
        .map_err(io)?;
    WriterLock::acquire(file).map(Some).map_err(|_| {
        Error::new(
            "writer_busy",
            "Another operation is changing the vault. Retry when it finishes.",
        )
    })
}

fn pending_id(catalog: &Catalog, label: &str, path: &str) -> Result<Option<String>> {
    let exists: bool = catalog.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='volume_registration')",
        [], |r| r.get(0),
    ).map_err(db)?;
    if !exists {
        return Ok(None);
    }
    catalog
        .db
        .query_row(
            "SELECT id FROM volume_registration WHERE label=?1 AND path=?2",
            params![label, path],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)
}

fn binding(config: &Config, vault: &str, id: &str) -> Result<String> {
    let bytes = serde_json::to_vec(&(vault, id, &config.catalog_path, &config.volumes))
        .map_err(|_| changed())?;
    Ok(digest(&bytes))
}

fn scratch(id: &str) -> Result<String> {
    Uuid::parse_str(id).map_err(|_| changed())?;
    Ok(format!(".modelprepper-volume-{id}.pending"))
}

fn marker_bytes(identity: &Identity) -> Result<Vec<u8>> {
    serde_json::to_vec(identity).map_err(|_| changed())
}

// Only remove our pending marker when its name and contents both agree with
// the recorded intent. The installer may have stopped midway through a write.
fn discard_partial(folder: &Path, identity: &Identity) -> Result<()> {
    let path = folder.join(scratch(&identity.volume_id)?);
    check_path(&path)?;
    if path.try_exists().map_err(io)? {
        let bytes = marker_bytes(identity)?;
        let meta = fs::symlink_metadata(&path).map_err(io)?;
        if !meta.is_file()
            || meta.len() > bytes.len() as u64
            || !bytes.starts_with(&fs::read(&path).map_err(io)?)
        {
            return Err(changed());
        }
        fs::remove_file(path).map_err(io)?;
    }
    Ok(())
}

// A crash after configuration replacement leaves a matching intent. Only the
// final appended volume is eligible. No arbitrary hand-edited disk is adopted.
pub(super) fn finish_pending(catalog: &Catalog, config: &Config) -> Result<()> {
    let Some(last) = config.volumes.last() else {
        return Ok(());
    };
    let path = last.path.to_str().ok_or_else(changed)?;
    let Some(id) = pending_id(catalog, &last.label, path)? else {
        return Ok(());
    };
    let mut original = config.clone();
    original.volumes.pop();
    original.validate()?;
    let owner = identities(catalog, &original)?;
    // Only a durable verified intent can finish after disconnection. The
    // normal status check still reports missing or mismatched media.
    let verified: Option<String> = catalog
        .db
        .query_row(
            "SELECT verified FROM volume_registration WHERE id=?1",
            [&id],
            |r| r.get(0),
        )
        .map_err(db)?;
    if owner.state != "ready"
        || Uuid::parse_str(&id).is_err()
        || verified != Some(binding(config, &owner.vault_id, &id)?)
    {
        return Err(changed());
    }
    let tx = catalog.db.unchecked_transaction().map_err(db)?;
    tx.execute(
        "INSERT INTO volumes(label,id,path) VALUES(?1,?2,?3)",
        params![last.label, id, path],
    )
    .map_err(db)?;
    tx.execute("DELETE FROM volume_registration WHERE id=?1", [id])
        .map_err(db)?;
    tx.commit().map_err(db)
}

pub fn register_volume(
    config_path: &Path,
    label: &str,
    folder: &Path,
    confirmation: Option<&str>,
) -> Result<VolumeRegistration> {
    register(config_path, label, folder, confirmation, |_| Ok(()))
}

fn register(
    config_path: &Path,
    label: &str,
    folder: &Path,
    confirmation: Option<&str>,
    checkpoint: impl Fn(&str) -> Result<()>,
) -> Result<VolumeRegistration> {
    if !folder.is_absolute() || folder.file_name().is_none() || !folder.is_dir() {
        return Err(Error::new(
            "invalid_volume_path",
            "Choose an existing empty folder below the disk root. Use its full path.",
        ));
    }
    let path = folder.to_str().ok_or_else(changed)?;
    if path.chars().any(char::is_control)
        || path.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
    {
        return Err(changed());
    }
    check_path(folder)?;
    check_path(config_path)?;
    let file = config_path.canonicalize().map_err(io)?;
    let text = read_text(&file)?;
    let config = locate(&Config::parse(&text)?, &file)?;
    let catalog = open_catalog(&config, false)?;
    let owner = identities(&catalog, &config)?;
    if owner.state != "ready" {
        return Err(Error::new(
            "vault_not_ready",
            "Finish initializing the vault first.",
        ));
    }
    if label.is_empty()
        || label.len() > 64
        || !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || config
            .volumes
            .iter()
            .any(|v| v.label.eq_ignore_ascii_case(label))
    {
        return Err(Error::new(
            "invalid_volume_label",
            "Use a unique name of 1 to 64 letters, digits, hyphens or underscores.",
        ));
    }
    if paths_overlap(folder, &config.stage_dir()) || paths_overlap(folder, &file) {
        return Err(Error::new(
            "overlapping_vault_paths",
            "Choose a folder outside the configuration and downloads folders.",
        ));
    }
    let updated = format!(
        "{text}\n[[volumes]]\nlabel = \"{label}\"\npath = {}\n",
        toml::Value::String(path.into())
    );
    if updated.len() as u64 > crate::cli::MAX_INPUT_BYTES {
        return Err(Error::new(
            "config_too_large",
            "The extended configuration would be too large to read.",
        ));
    }
    let extended = locate(&Config::parse(&updated)?, &file)?;
    if extended.canonical_bytes()? != config.canonical_bytes()?
        || extended.volumes.len() != config.volumes.len() + 1
        || extended
            .volumes
            .last()
            .is_none_or(|v| v.label != label || v.path.as_os_str() != folder.as_os_str())
    {
        return Err(changed());
    }
    let stamp = folder_identity(folder)?;
    filesystem::admit(folder, Purpose::Payload)?;
    let pending = pending_id(&catalog, label, path)?;
    let marker = folder.join(MARKER);
    check_path(&marker)?;
    if let Some(id) = &pending {
        only_entries(folder, &[MARKER, &scratch(id)?])?;
    } else {
        only_entries(folder, &[])?;
    }
    let existing = if marker.try_exists().map_err(io)? {
        let identity = read_identity(&marker)?;
        if identity.schema_version != 1
            || identity.vault_id != owner.vault_id
            || identity.label != label
            || pending.as_deref() != Some(&identity.volume_id)
        {
            return Err(changed());
        }
        Some(identity.volume_id)
    } else {
        None
    };
    let mut shared_with = Vec::new();
    for v in &config.volumes {
        if v.path.is_dir() && filesystem::same_filesystem(folder, &v.path)? {
            shared_with.push(v.label.clone());
        }
    }
    let preview_bytes = serde_json::to_vec(&(
        "modelprepper.register.v1",
        &file,
        &owner.vault_id,
        digest(text.as_bytes()),
        label,
        path,
        stamp,
        &existing,
        &shared_with,
    ))
    .map_err(|_| changed())?;
    let mut report = VolumeRegistration {
        schema_version: 1,
        status: "volume_preview",
        vault_id: owner.vault_id,
        config: file.clone(),
        label: label.into(),
        path: folder.to_owned(),
        shared_with,
        available_bytes: fs4::available_space(folder).map_err(io)?,
        reserve_bytes: config.storage.min_free_bytes,
        confirmation: digest(&preview_bytes),
        transfer_authorized: false,
        workspace_bytes: None,
    };
    let Some(token) = confirmation else {
        return Ok(report);
    };
    if token != report.confirmation
        || read_text(&file)? != text
        || folder_identity(folder)? != stamp
    {
        return Err(changed());
    }
    // Intent, marker, config, catalog. A retry before config replacement uses
    // the same marker. Once replaced, the next catalog open completes the row.
    catalog
        .db
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS volume_registration(
        label TEXT NOT NULL, path TEXT NOT NULL, id TEXT NOT NULL UNIQUE, verified TEXT,
        PRIMARY KEY(label,path)) STRICT;",
        )
        .map_err(db)?;
    if let Some(id) = pending {
        discard_partial(
            folder,
            &Identity {
                schema_version: 1,
                vault_id: report.vault_id.clone(),
                label: label.into(),
                volume_id: id,
            },
        )?;
    }
    let identity = Identity {
        schema_version: 1,
        vault_id: report.vault_id.clone(),
        volume_id: existing
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
        label: label.into(),
    };
    catalog
        .db
        .execute(
            "INSERT INTO volume_registration(label,path,id) VALUES(?1,?2,?3)
         ON CONFLICT(label,path) DO UPDATE SET id=excluded.id,verified=NULL",
            params![label, path, identity.volume_id],
        )
        .map_err(db)?;
    checkpoint("intent")?;
    if folder_identity(folder)? != stamp {
        return Err(changed());
    }
    if existing.is_none() {
        only_entries(folder, &[])?;
        let mut temp = tempfile::Builder::new()
            .prefix(&scratch(&identity.volume_id)?)
            .rand_bytes(0)
            .tempfile_in(folder)
            .map_err(io)?;
        let bytes = marker_bytes(&identity)?;
        temp.write_all(&bytes).map_err(io)?;
        temp.as_file().sync_all().map_err(io)?;
        if folder_identity(folder)? != stamp {
            return Err(changed());
        }
        temp.persist_noclobber(&marker).map_err(|e| io(e.error))?;
    }
    sync_directory(folder)?;
    checkpoint("marker")?;
    only_entries(folder, &[MARKER])?;
    if read_identity(&marker)? != identity
        || folder_identity(folder)? != stamp
        || read_text(&file)? != text
    {
        return Err(changed());
    }
    let verified = binding(&extended, &report.vault_id, &identity.volume_id)?;
    catalog
        .db
        .execute(
            "UPDATE volume_registration SET verified=?1 WHERE id=?2",
            params![verified, identity.volume_id],
        )
        .map_err(db)?;
    crate::settings::write_atomically(&file, updated.as_bytes())?;
    sync_directory(file.parent().ok_or_else(changed)?)?;
    checkpoint("config")?;
    finish_pending(&catalog, &extended)?;
    report.status = "volume_registered";
    Ok(report)
}

#[cfg(test)]
#[path = "tests/register.rs"]
mod tests;
