//! Standalone, private SQLite catalog snapshots.
use super::{check_path, db, identities, io, is_link_or_reparse, open_catalog, sync_directory};
use crate::{
    Config, Error, Result, config::paths_overlap, filesystem, integrity::hash_exact,
    validation::validate_hex, writer_lock::WriterLock,
};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub struct CatalogBackup {
    pub schema_version: u32,
    pub vault_id: String,
    pub output: PathBuf,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CatalogRestore {
    pub schema_version: u32,
    pub vault_id: String,
    pub snapshot: PathBuf,
    pub catalog_path: PathBuf,
    pub size_bytes: u64,
    pub sha256: String,
    pub custody_count: u64,
    pub replica_count: u64,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

/// Copy committed SQLite pages, including WAL state, under the normal catalog lock.
/// A catalog snapshot includes historical grants and private reviews.
pub fn backup_catalog(config: &Config, output: &Path) -> Result<CatalogBackup> {
    backup_catalog_for(config, output, None)
}

/// Bind a desktop request to the library the user saw, under the writer lock.
pub fn backup_catalog_for(
    config: &Config,
    output: &Path,
    expected_vault: Option<&str>,
) -> Result<CatalogBackup> {
    let catalog = open_catalog(config, false)?;
    let ownership = identities(&catalog, config)?;
    if expected_vault.is_some_and(|id| id != ownership.vault_id) {
        return Err(Error::new(
            "vault_changed",
            "The vault changed. Reopen the library before backing up.",
        ));
    }
    if ownership.state != "ready" {
        return Err(Error::new(
            "vault_not_ready",
            "finish vault initialization before backing up the catalog",
        ));
    }
    let requested = std::env::current_dir().map_err(io)?.join(output);
    let leaf = requested
        .file_name()
        .ok_or_else(|| Error::new("invalid_output", "choose a new backup file"))?;
    if ["-wal", "-journal", "-shm"].iter().any(|suffix| {
        leaf.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(suffix)
    }) {
        return Err(Error::new(
            "invalid_output",
            "a SQLite sidecar cannot be a snapshot filename",
        ));
    }
    let directory = requested
        .parent()
        .ok_or_else(|| Error::new("invalid_output", "choose a backup directory"))?;
    check_path(directory)?;
    let directory = canonical_managed_path(directory)?;
    let output = directory.join(leaf);
    if managed_overlap(&output, config)? {
        return Err(Error::new(
            "overlapping_vault_paths",
            "place the snapshot outside the catalog, downloads folder and all managed volume trees",
        ));
    }
    require_unused(&output)?;
    filesystem::admit(&directory, filesystem::Purpose::Catalog)?;
    // SQLite may create sidecars. Keep all intermediate files together and private.
    let work = tempfile::Builder::new()
        .prefix(".modelprepper-backup-")
        .tempdir_in(&directory)
        .map_err(io)?;
    let temporary = tempfile::NamedTempFile::new_in(work.path()).map_err(io)?;
    let mut snapshot =
        Connection::open_with_flags(temporary.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(db)?;
    super::harden_sqlite(&snapshot)?;
    if Backup::new(&catalog.db, &mut snapshot)
        .map_err(db)?
        .step(-1)
        .map_err(db)?
        != StepResult::Done
    {
        return Err(Error::new(
            "backup_busy",
            "SQLite could not finish the snapshot; retry after other database activity completes",
        ));
    }
    drop(catalog);
    let mode: String = snapshot
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .map_err(db)?;
    let integrity: String = snapshot
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(db)?;
    if mode != "delete" || integrity != "ok" {
        return Err(Error::new(
            "invalid_backup",
            "SQLite could not confirm a standalone, intact catalog",
        ));
    }
    snapshot.close().map_err(|(_, e)| db(e))?;
    temporary.as_file().sync_all().map_err(io)?;
    let size_bytes = temporary.as_file().metadata().map_err(io)?.len();
    let hash = hash_exact(
        temporary.reopen().map_err(io)?,
        size_bytes,
        crate::inventory::HashAlgorithm::Sha256,
        |_| {},
    )?;
    require_unused(&output)?;
    temporary.persist_noclobber(&output).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::new("output_exists", "choose a new backup file")
        } else {
            io(e.error)
        }
    })?;
    sync_directory(&directory)?;
    Ok(CatalogBackup {
        schema_version: 1,
        vault_id: ownership.vault_id,
        output,
        size_bytes,
        sha256: hash.sha256,
    })
}

// A leftover SQLite sidecar could affect a subsequently opened snapshot.
fn require_unused(path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(&name) {
            Ok(_) => {
                return Err(Error::new(
                    "output_exists",
                    "choose a new backup filename with no SQLite sidecars",
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
    }
    Ok(())
}

/// Restore a previously saved standalone catalog snapshot into a missing catalog directory.
/// Never overwrites an existing catalog database or SQLite sidecar.
pub fn restore_catalog_snapshot(
    config: &Config,
    snapshot: &Path,
    expected_sha256: Option<&str>,
) -> Result<CatalogRestore> {
    restore_catalog_snapshot_with_progress(config, snapshot, expected_sha256, |_, _| {})
}

/// Observe verification of the staged snapshot before SQLite validation and publication.
pub fn restore_catalog_snapshot_with_progress(
    config: &Config,
    snapshot: &Path,
    expected_sha256: Option<&str>,
    mut progress: impl FnMut(u64, u64),
) -> Result<CatalogRestore> {
    config.validate()?;
    super::validate_locations(config)?;
    if let Some(expected) = expected_sha256 {
        validate_hex(expected, 64)?;
    }
    let requested = std::env::current_dir().map_err(io)?.join(snapshot);
    let leaf = requested
        .file_name()
        .ok_or_else(|| Error::new("invalid_snapshot", "choose a catalog snapshot file"))?;
    if ["-wal", "-journal", "-shm"].iter().any(|suffix| {
        leaf.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(suffix)
    }) {
        return Err(Error::new(
            "invalid_snapshot",
            "a SQLite sidecar cannot be restored as a catalog snapshot",
        ));
    }
    check_path(&requested)?;
    let meta = fs::symlink_metadata(&requested).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::new("invalid_snapshot", "snapshot file does not exist")
        } else {
            io(error)
        }
    })?;
    if !meta.is_file() || is_link_or_reparse(&meta) {
        return Err(Error::new(
            "invalid_snapshot",
            "snapshot must be a regular local file, not a directory or symlink",
        ));
    }
    let canonical_snapshot = requested.canonicalize().map_err(io)?;
    if managed_overlap(&canonical_snapshot, config)? {
        return Err(Error::new(
            "overlapping_vault_paths",
            "keep the snapshot outside the catalog, downloads folder and all managed volume trees",
        ));
    }

    check_path(&config.catalog_path)?;
    filesystem::admit(&config.catalog_path, filesystem::Purpose::Catalog)?;
    let database = config.catalog_path.join("catalog.sqlite3");
    require_no_catalog(&database)?;
    super::only_entries(&config.catalog_path, &["writer.lock"])?;

    let catalog_dir_exists = match fs::symlink_metadata(&config.catalog_path) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) || !meta.is_dir() {
                return Err(Error::new(
                    "unsafe_vault_path",
                    "catalog path must be a real directory",
                ));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(io(error)),
    };
    if !catalog_dir_exists {
        let pre_dir = tempfile::Builder::new()
            .prefix(".modelprepper-restore-")
            .tempdir()
            .map_err(io)?;
        let (_pre_staged, _pre_bytes, _pre_hash) = stage_and_validate_snapshot(
            &canonical_snapshot,
            pre_dir.path(),
            config,
            expected_sha256,
            &mut progress,
        )?;
        fs::create_dir_all(&config.catalog_path).map_err(io)?;
        sync_directory(&config.catalog_path)?;
    }

    let lock_path = config.catalog_path.join("writer.lock");
    check_path(&lock_path)?;
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(io)?;
    let _writer = WriterLock::acquire(lock_file)
        .map_err(|_| Error::new("writer_busy", "another process owns the vault writer lock"))?;
    check_path(&config.catalog_path)?;
    require_no_catalog(&database)?;
    super::only_entries(&config.catalog_path, &["writer.lock"])?;

    let work = tempfile::Builder::new()
        .prefix(".modelprepper-restore-")
        .tempdir_in(&config.catalog_path)
        .map_err(io)?;
    let mut noop_progress = |_, _| {};
    let progress_cb: &mut dyn FnMut(u64, u64) = if catalog_dir_exists {
        &mut progress
    } else {
        &mut noop_progress
    };
    let (staged, size_bytes, hash_sha256) = stage_and_validate_snapshot(
        &canonical_snapshot,
        work.path(),
        config,
        expected_sha256,
        progress_cb,
    )?;

    staged.persist_noclobber(&database).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::new(
                "catalog_exists",
                "catalog restoration is only for a missing database",
            )
        } else {
            io(e.error)
        }
    })?;
    drop(work);
    sync_directory(&config.catalog_path)?;

    // Keep the writer lock held through validation, schema migration, and pending registration.
    let connection =
        Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(db)?;
    super::harden_sqlite(&connection)?;
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(db)?;
    if !matches!(version, 1..=11) {
        return Err(Error::new(
            "unsupported_catalog_schema",
            "catalog schema is not supported",
        ));
    }
    connection
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
        .map_err(db)?;
    super::migrate_catalog_schema(&connection, version)?;
    let catalog = super::Catalog {
        db: connection,
        _writer,
    };
    super::register::finish_pending(&catalog, config)?;
    let ownership = identities(&catalog, config)?;
    let custody_count: i64 = catalog
        .db
        .query_row("SELECT COUNT(*) FROM custody", [], |r| r.get(0))
        .map_err(db)?;
    let replica_count: i64 = catalog
        .db
        .query_row("SELECT COUNT(*) FROM replicas", [], |r| r.get(0))
        .map_err(db)?;
    Ok(CatalogRestore {
        schema_version: 1,
        vault_id: ownership.vault_id,
        snapshot: canonical_snapshot,
        catalog_path: config.catalog_path.clone(),
        size_bytes,
        sha256: hash_sha256,
        custody_count: u64::try_from(custody_count).unwrap_or(0),
        replica_count: u64::try_from(replica_count).unwrap_or(0),
        network_contact: false,
        transfer_authorized: false,
    })
}

fn canonical_managed_path(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(canonical) => Ok(canonical),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut suffix = Vec::new();
            let mut cursor = path;
            while let Some(name) = cursor.file_name() {
                suffix.push(name.to_os_string());
                let Some(parent) = cursor.parent() else {
                    break;
                };
                cursor = parent;
                match fs::canonicalize(cursor) {
                    Ok(mut resolved) => {
                        for part in suffix.into_iter().rev() {
                            resolved.push(part);
                        }
                        return Ok(resolved);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(io(err)),
                }
            }
            Ok(path.to_path_buf())
        }
        Err(error) => Err(io(error)),
    }
}

fn managed_overlap(candidate: &Path, config: &Config) -> Result<bool> {
    let candidate = canonical_managed_path(candidate)?;
    if paths_overlap(&candidate, &canonical_managed_path(&config.catalog_path)?)
        || paths_overlap(&candidate, &canonical_managed_path(&config.stage_dir())?)
    {
        return Ok(true);
    }
    for volume in &config.volumes {
        if paths_overlap(&candidate, &canonical_managed_path(&volume.path)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn stage_and_validate_snapshot(
    canonical_snapshot: &Path,
    stage_dir: &Path,
    config: &Config,
    expected_sha256: Option<&str>,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(tempfile::NamedTempFile, u64, String)> {
    let mut staged = tempfile::NamedTempFile::new_in(stage_dir).map_err(io)?;
    let size_bytes = {
        let mut input = fs::File::open(canonical_snapshot).map_err(io)?;
        let copied = std::io::copy(&mut input, staged.as_file_mut()).map_err(io)?;
        staged.as_file().sync_all().map_err(io)?;
        copied
    };
    let hash = hash_exact(
        staged.reopen().map_err(io)?,
        size_bytes,
        crate::inventory::HashAlgorithm::Sha256,
        |done| progress(done, size_bytes),
    )?;
    if let Some(expected) = expected_sha256
        && hash.sha256 != expected
    {
        return Err(Error::new(
            "checksum_mismatch",
            "snapshot SHA-256 does not match the expected checksum",
        ));
    }

    let inspect = Connection::open_with_flags(staged.path(), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| Error::new("invalid_snapshot", "snapshot is not a readable SQLite file"))?;
    super::harden_sqlite(&inspect)?;
    let version: u32 = inspect
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| {
            Error::new(
                "invalid_snapshot",
                "snapshot is not a valid SQLite database",
            )
        })?;
    if !matches!(version, 1..=11) {
        return Err(Error::new(
            "unsupported_catalog_schema",
            "snapshot catalog schema is not supported",
        ));
    }
    let integrity: String = inspect
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|_| Error::new("invalid_snapshot", "snapshot failed SQLite integrity_check"))?;
    if integrity != "ok" {
        return Err(Error::new(
            "invalid_snapshot",
            "snapshot failed SQLite integrity_check",
        ));
    }
    let vault_count: i64 = inspect
        .query_row("SELECT COUNT(*) FROM vault", [], |r| r.get(0))
        .map_err(|_| Error::new("invalid_snapshot", "snapshot is missing vault identity"))?;
    if vault_count != 1 {
        return Err(Error::new(
            "invalid_snapshot",
            "snapshot must contain one vault identity",
        ));
    }
    let (vault_id, state): (String, String) = inspect
        .query_row("SELECT id, state FROM vault", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|_| Error::new("invalid_snapshot", "snapshot is missing vault identity"))?;
    uuid::Uuid::parse_str(&vault_id)
        .map_err(|_| Error::new("invalid_snapshot", "snapshot vault identity is invalid"))?;
    if !matches!(state.as_str(), "initializing" | "ready") {
        return Err(Error::new(
            "invalid_snapshot",
            "snapshot vault state is invalid",
        ));
    }
    let mut stmt = inspect
        .prepare("SELECT label, id, path FROM volumes ORDER BY label")
        .map_err(db)?;
    let rows: Vec<(String, String, PathBuf)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                PathBuf::from(r.get::<_, String>(2)?),
            ))
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    if rows.len() != config.volumes.len()
        || !rows.iter().all(|(label, vol_id, path)| {
            uuid::Uuid::parse_str(vol_id).is_ok()
                && config
                    .volumes
                    .iter()
                    .any(|v| &v.label == label && &v.path == path)
        })
    {
        return Err(Error::new(
            "volume_configuration_changed",
            "snapshot volumes do not match this configuration",
        ));
    }
    drop(stmt);
    drop(inspect);
    Ok((staged, size_bytes, hash.sha256))
}

fn require_no_catalog(database: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = database.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(&name) {
            Ok(_) => {
                return Err(Error::new(
                    "catalog_exists",
                    "catalog restoration is only for a missing database",
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod restore_tests {
    use super::*;
    use crate::vault::{import_baseline, initialize, locate, protect_plan, protected_plans};
    use tempfile::TempDir;

    #[test]
    fn restore_catalog_snapshot_recovers_custody_and_protection_and_refuses_tampering() {
        let dir = TempDir::new().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let config_path = root.join("config.toml");
        let mut config = Config::default_for("catalog".into(), "models".into());
        config.storage.min_free_bytes = 1_000_000;
        fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
        let config = locate(&config, &config_path).unwrap();
        initialize(&config).unwrap();

        let src = root.join("model-src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("model.gguf"), b"bytes").unwrap();
        let model = import_baseline(
            &config,
            &src,
            "example/restore-test",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        protect_plan(&config, &model.plan_id, Some("Snapshot pin")).unwrap();

        let snap = root.join("catalog-snap.sqlite3");
        let backup = backup_catalog(&config, &snap).unwrap();

        // Refuses while catalog still exists.
        assert_eq!(
            restore_catalog_snapshot(&config, &snap, Some(&backup.sha256))
                .unwrap_err()
                .code,
            "catalog_exists"
        );

        // Remove catalog and sidecars.
        for name in [
            "catalog.sqlite3",
            "catalog.sqlite3-wal",
            "catalog.sqlite3-shm",
        ] {
            let _ = fs::remove_file(config.catalog_path.join(name));
        }

        // Refuses wrong checksum.
        let wrong_hash = "0".repeat(64);
        assert_eq!(
            restore_catalog_snapshot(&config, &snap, Some(&wrong_hash))
                .unwrap_err()
                .code,
            "checksum_mismatch"
        );

        // Refuses missing snapshot and non-SQLite snapshot files cleanly.
        assert_eq!(
            restore_catalog_snapshot(&config, &root.join("missing.sqlite3"), None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
        let junk = root.join("junk.sqlite3");
        fs::write(&junk, b"not-a-sqlite-db").unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &junk, None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );

        // Refuses SQLite sidecar names.
        assert_eq!(
            restore_catalog_snapshot(&config, &root.join("snap.sqlite3-wal"), None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );

        // Refuses snapshot inside the catalog or volume tree.
        let inside = config.volumes[0].path.join("inside.sqlite3");
        fs::copy(&snap, &inside).unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &inside, None)
                .unwrap_err()
                .code,
            "overlapping_vault_paths"
        );
        fs::remove_file(&inside).unwrap();

        // Refuses directory as snapshot.
        assert_eq!(
            restore_catalog_snapshot(&config, &src, None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );

        // Refuses unsupported schema version, invalid vault state, and mismatched volumes.
        let bad_schema = root.join("bad-schema.sqlite3");
        fs::copy(&snap, &bad_schema).unwrap();
        Connection::open(&bad_schema)
            .unwrap()
            .execute_batch("PRAGMA user_version=99;")
            .unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &bad_schema, None)
                .unwrap_err()
                .code,
            "unsupported_catalog_schema"
        );

        let bad_state = root.join("bad-state.sqlite3");
        fs::copy(&snap, &bad_state).unwrap();
        Connection::open(&bad_state)
            .unwrap()
            .execute_batch("UPDATE vault SET state='broken';")
            .unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &bad_state, None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );

        let bad_vol = root.join("bad-vol.sqlite3");
        fs::copy(&snap, &bad_vol).unwrap();
        Connection::open(&bad_vol)
            .unwrap()
            .execute_batch("UPDATE volumes SET path='/other/path';")
            .unwrap();
        fs::remove_dir_all(&config.catalog_path).unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &bad_vol, None)
                .unwrap_err()
                .code,
            "volume_configuration_changed"
        );
        // Failed validation never creates config.catalog_path prematurely.
        assert!(!config.catalog_path.exists());

        // Non-empty catalog directory with unrelated files is refused without creating a catalog.
        fs::create_dir(&config.catalog_path).unwrap();
        fs::write(config.catalog_path.join("stray.txt"), b"keep").unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &snap, Some(&backup.sha256))
                .unwrap_err()
                .code,
            "directory_not_empty"
        );
        assert!(!config.catalog_path.join("catalog.sqlite3").exists());
        fs::remove_dir_all(&config.catalog_path).unwrap();

        // Succeeds with verified checksum and restores custody + protection rows.
        let restored = restore_catalog_snapshot(&config, &snap, Some(&backup.sha256)).unwrap();
        assert_eq!(restored.vault_id, backup.vault_id);
        assert_eq!(restored.sha256, backup.sha256);
        assert_eq!(restored.custody_count, 1);
        assert_eq!(restored.replica_count, 0);
        assert!(!restored.network_contact);
        assert!(!restored.transfer_authorized);
        assert!(crate::present::render_catalog_restore(&restored, false, 80).contains("restored"));
        let pins = protected_plans(&config).unwrap();
        assert_eq!(pins.protected.len(), 1);
        assert_eq!(pins.protected[0].reason, "Snapshot pin");

        // Refuses snapshot with multiple vault rows.
        let multi_vault = root.join("multi-vault.sqlite3");
        fs::copy(&snap, &multi_vault).unwrap();
        Connection::open(&multi_vault)
            .unwrap()
            .execute_batch("INSERT INTO vault VALUES ('extra', 'ready');")
            .unwrap();
        fs::remove_dir_all(&config.catalog_path).unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &multi_vault, None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
    }

    #[test]
    fn snapshot_restore_rejects_sidecars_missing_dirs_overlaps_and_creates_missing_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let config = crate::Config::default_for(root.join("catalog"), root.join("primary"));
        crate::vault::initialize(&config).unwrap();
        let snap = root.join("ok-backup.sqlite3");
        let backup = backup_catalog_for(&config, &snap, None).unwrap();

        for suffix in ["bad-wal", "bad-shm", "bad-journal"] {
            let p = root.join(suffix);
            fs::copy(&snap, &p).unwrap();
            assert_eq!(
                restore_catalog_snapshot(&config, &p, None)
                    .unwrap_err()
                    .code,
                "invalid_snapshot"
            );
        }
        assert_eq!(
            restore_catalog_snapshot(&config, &root.join("does-not-exist.sqlite3"), None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
        let dir_snap = root.join("dir-snap");
        fs::create_dir_all(&dir_snap).unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &dir_snap, None)
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
        let inside_stage = config.stage_dir().join("inside.sqlite3");
        fs::create_dir_all(config.stage_dir()).unwrap();
        fs::copy(&snap, &inside_stage).unwrap();
        assert_eq!(
            restore_catalog_snapshot(&config, &inside_stage, None)
                .unwrap_err()
                .code,
            "overlapping_vault_paths"
        );

        // Removing the catalog directory exercises catalog_dir_exists == false creation on restore.
        fs::remove_dir_all(&config.catalog_path).unwrap();
        let restored = restore_catalog_snapshot(&config, &snap, Some(&backup.sha256)).unwrap();
        assert_eq!(restored.sha256, backup.sha256);
        assert!(config.catalog_path.join("catalog.sqlite3").is_file());
    }
}

#[cfg(test)]
#[path = "tests/backup.rs"]
mod tests;
