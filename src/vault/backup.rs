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
use zeroize::Zeroizing;

#[derive(Debug, Serialize)]
pub struct CatalogBackup {
    pub schema_version: u32,
    pub vault_id: String,
    pub output: PathBuf,
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(default)]
    pub encrypted: bool,
}

const ENC_MAGIC: &[u8; 8] = b"MPENC001";
const ENC_VERSION: u32 = 1;
const ENC_ITERATIONS: u32 = 600_000;
const ENC_HEADER_LEN: usize = 52;
const ENC_SALT_LEN: usize = 16;
const ENC_NONCE_LEN: usize = 12;
const ENC_TAG_LEN: usize = 16;
const PASSPHRASE_FILE_CAP: u64 = 4096;
const MAX_ENCRYPTED_SNAPSHOT_BYTES: u64 = 256 * 1024 * 1024;

/// Read a backup passphrase from either a regular non-symlink file or an environment variable.
/// Never accepts passphrases directly on command-line arguments.
pub fn read_passphrase(file: Option<&Path>, env_var: Option<&str>) -> Result<Zeroizing<Vec<u8>>> {
    if file.is_some() && env_var.is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "provide either --passphrase-file or --passphrase-env, not both",
        ));
    }
    let raw = if let Some(path) = file {
        check_path(path)?;
        let meta = fs::symlink_metadata(path)
            .map_err(|_| Error::new("invalid_passphrase", "passphrase file does not exist"))?;
        if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > PASSPHRASE_FILE_CAP {
            return Err(Error::new(
                "invalid_passphrase",
                "passphrase file must be a regular file within 4 KiB",
            ));
        }
        let mut bytes = Zeroizing::new(Vec::new());
        use std::io::Read;
        fs::File::open(path)
            .map_err(io)?
            .take(PASSPHRASE_FILE_CAP + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() as u64 > PASSPHRASE_FILE_CAP {
            return Err(Error::new(
                "invalid_passphrase",
                "passphrase file exceeds 4 KiB limit",
            ));
        }
        bytes
    } else if let Some(name) = env_var {
        let value = std::env::var(name).map_err(|_| {
            Error::new(
                "invalid_passphrase",
                format!("environment variable {name} is not set"),
            )
        })?;
        Zeroizing::new(value.into_bytes())
    } else {
        return Err(Error::new(
            "passphrase_required",
            "provide --passphrase-file or --passphrase-env",
        ));
    };
    let mut trimmed = raw;
    while matches!(trimmed.last(), Some(b'\n' | b'\r')) {
        trimmed.pop();
    }
    if trimmed.is_empty() {
        return Err(Error::new(
            "invalid_passphrase",
            "backup passphrase must not be empty",
        ));
    }
    Ok(trimmed)
}

fn derive_backup_key(
    passphrase: &[u8],
    salt: &[u8],
    iterations: u32,
) -> Result<Zeroizing<[u8; 32]>> {
    let iter = std::num::NonZeroU32::new(iterations)
        .ok_or_else(|| Error::new("invalid_snapshot", "invalid PBKDF2 iteration count"))?;
    let mut key = Zeroizing::new([0u8; 32]);
    aws_lc_rs::pbkdf2::derive(
        aws_lc_rs::pbkdf2::PBKDF2_HMAC_SHA256,
        iter,
        salt,
        passphrase,
        key.as_mut(),
    );
    Ok(key)
}

fn encrypt_snapshot_bytes(plaintext: &[u8], passphrase: &[u8]) -> Result<Vec<u8>> {
    use aws_lc_rs::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
    use aws_lc_rs::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    let mut salt = [0u8; ENC_SALT_LEN];
    let mut nonce_bytes = [0u8; ENC_NONCE_LEN];
    rng.fill(&mut salt)
        .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
    rng.fill(&mut nonce_bytes)
        .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
    let mut header = [0u8; ENC_HEADER_LEN];
    header[0..8].copy_from_slice(ENC_MAGIC);
    header[8..12].copy_from_slice(&ENC_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&ENC_ITERATIONS.to_le_bytes());
    header[16..32].copy_from_slice(&salt);
    header[32..44].copy_from_slice(&nonce_bytes);
    header[44..52].copy_from_slice(&(plaintext.len() as u64).to_le_bytes());

    let key_bytes = derive_backup_key(passphrase, &salt, ENC_ITERATIONS)?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key_bytes.as_ref())
        .map_err(|_| Error::new("crypto_failed", "failed to initialize AEAD cipher"))?;
    let key = LessSafeKey::new(unbound);
    let mut in_out = Vec::with_capacity(plaintext.len() + ENC_TAG_LEN);
    in_out.extend_from_slice(plaintext);
    if key
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(&header[..]),
            &mut in_out,
        )
        .is_err()
    {
        zeroize::Zeroize::zeroize(&mut in_out);
        return Err(Error::new(
            "crypto_failed",
            "failed to encrypt catalog snapshot",
        ));
    }

    let mut out = Vec::with_capacity(ENC_HEADER_LEN + in_out.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&in_out);
    Ok(out)
}

fn decrypt_snapshot_bytes(envelope: &[u8], passphrase: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    use aws_lc_rs::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
    if envelope.len() < ENC_HEADER_LEN + ENC_TAG_LEN || &envelope[0..8] != ENC_MAGIC {
        return Err(Error::new(
            "decryption_failed",
            "encrypted catalog snapshot header is invalid",
        ));
    }
    let header = &envelope[..ENC_HEADER_LEN];
    let version = u32::from_le_bytes(header[8..12].try_into().expect("4 bytes"));
    let iterations = u32::from_le_bytes(header[12..16].try_into().expect("4 bytes"));
    let salt = &header[16..32];
    let nonce_bytes: [u8; ENC_NONCE_LEN] = header[32..44].try_into().expect("12 bytes");
    let plaintext_len = u64::from_le_bytes(header[44..52].try_into().expect("8 bytes"));
    let expected_len = (ENC_HEADER_LEN as u64)
        .checked_add(plaintext_len)
        .and_then(|n| n.checked_add(ENC_TAG_LEN as u64));
    if version != ENC_VERSION
        || !(10_000..=5_000_000).contains(&iterations)
        || expected_len != Some(envelope.len() as u64)
    {
        return Err(Error::new(
            "decryption_failed",
            "encrypted catalog snapshot parameters are unsupported or tampered",
        ));
    }
    let key_bytes = derive_backup_key(passphrase, salt, iterations)?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key_bytes.as_ref())
        .map_err(|_| Error::new("crypto_failed", "failed to initialize AEAD cipher"))?;
    let key = LessSafeKey::new(unbound);
    let mut buf = Zeroizing::new(envelope[ENC_HEADER_LEN..].to_vec());
    let plain_len = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(header),
            &mut buf,
        )
        .map_err(|_| {
            Error::new(
                "decryption_failed",
                "could not decrypt catalog snapshot; check passphrase and file integrity",
            )
        })?
        .len();
    buf.truncate(plain_len);
    Ok(buf)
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
    backup_catalog_with_options(config, output, expected_vault, None)
}

/// Create a standalone catalog snapshot, optionally authenticated-encrypted with
/// PBKDF2-HMAC-SHA256 + ChaCha20-Poly1305 (`MPENC001` envelope).
pub fn backup_catalog_with_options(
    config: &Config,
    output: &Path,
    expected_vault: Option<&str>,
    passphrase: Option<&[u8]>,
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
    // SQLite may create sidecars. For encrypted backups, stage the plaintext snapshot
    // inside the private catalog directory so unencrypted pages never touch external media.
    let encrypted = passphrase.is_some();
    let stage_parent = if encrypted {
        config.catalog_path.as_path()
    } else {
        directory.as_path()
    };
    let work = tempfile::Builder::new()
        .prefix(".modelprepper-backup-")
        .tempdir_in(stage_parent)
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
    let (out_work, final_temp, size_bytes, sha256) = if let Some(pass) = passphrase {
        use std::io::Write;
        let plaintext = Zeroizing::new(fs::read(temporary.path()).map_err(io)?);
        let ciphertext = encrypt_snapshot_bytes(&plaintext, pass)?;
        drop(plaintext);
        drop(temporary);
        drop(work);
        let enc_work = tempfile::Builder::new()
            .prefix(".modelprepper-backup-")
            .tempdir_in(&directory)
            .map_err(io)?;
        let mut enc_temp = tempfile::NamedTempFile::new_in(enc_work.path()).map_err(io)?;
        enc_temp.write_all(&ciphertext).map_err(io)?;
        enc_temp.as_file().sync_all().map_err(io)?;
        let len = ciphertext.len() as u64;
        let hash = hash_exact(
            enc_temp.reopen().map_err(io)?,
            len,
            crate::inventory::HashAlgorithm::Sha256,
            |_| {},
        )?;
        (enc_work, enc_temp, len, hash.sha256)
    } else {
        let len = temporary.as_file().metadata().map_err(io)?.len();
        let hash = hash_exact(
            temporary.reopen().map_err(io)?,
            len,
            crate::inventory::HashAlgorithm::Sha256,
            |_| {},
        )?;
        (work, temporary, len, hash.sha256)
    };
    require_unused(&output)?;
    final_temp.persist_noclobber(&output).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::new("output_exists", "choose a new backup file")
        } else {
            io(e.error)
        }
    })?;
    drop(out_work);
    sync_directory(&directory)?;
    Ok(CatalogBackup {
        schema_version: 1,
        vault_id: ownership.vault_id,
        output,
        size_bytes,
        sha256,
        encrypted,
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
    progress: impl FnMut(u64, u64),
) -> Result<CatalogRestore> {
    restore_catalog_snapshot_with_options(config, snapshot, expected_sha256, None, progress)
}

/// Restore either a plaintext SQLite snapshot or an `MPENC001` authenticated-encrypted snapshot.
pub fn restore_catalog_snapshot_with_options(
    config: &Config,
    snapshot: &Path,
    expected_sha256: Option<&str>,
    passphrase: Option<&[u8]>,
    mut progress: impl FnMut(u64, u64),
) -> Result<CatalogRestore> {
    restore_catalog_snapshot_inner(config, snapshot, expected_sha256, passphrase, &mut progress)
}

fn restore_catalog_snapshot_inner(
    config: &Config,
    snapshot: &Path,
    expected_sha256: Option<&str>,
    passphrase: Option<&[u8]>,
    progress: &mut dyn FnMut(u64, u64),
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
        fs::create_dir_all(&config.catalog_path).map_err(io)?;
        sync_directory(&config.catalog_path)?;
    }

    let cleanup_created_dir = |created: bool| {
        if created {
            let _ = fs::remove_file(config.catalog_path.join("writer.lock"));
            let _ = fs::remove_dir(&config.catalog_path);
        }
    };

    let result = (|| -> Result<CatalogRestore> {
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

        // Stage, decrypt, validate, and migrate strictly inside the private catalog directory
        // before publishing catalog.sqlite3 atomically.
        let work = tempfile::Builder::new()
            .prefix(".modelprepper-restore-")
            .tempdir_in(&config.catalog_path)
            .map_err(io)?;
        let (staged, size_bytes, hash_sha256) = stage_and_validate_snapshot(
            &canonical_snapshot,
            work.path(),
            config,
            expected_sha256,
            passphrase,
            &mut *progress,
        )?;
        let (custody_count, replica_count) = {
            let staged_conn =
                Connection::open_with_flags(staged.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
                    .map_err(db)?;
            super::harden_sqlite(&staged_conn)?;
            let version: u32 = staged_conn
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(db)?;
            if !matches!(version, 1..=12) {
                return Err(Error::new(
                    "unsupported_catalog_schema",
                    "catalog schema is not supported",
                ));
            }
            staged_conn
                .execute_batch(
                    "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
                )
                .map_err(db)?;
            super::migrate_catalog_schema(&staged_conn, version)?;
            let custody_rows: Vec<(String, String, String)> = {
                let mut stmt = staged_conn
                    .prepare("SELECT repo_id, resolved_revision, relative_dir FROM custody")
                    .map_err(|_| {
                        Error::new("invalid_snapshot", "snapshot is missing custody table")
                    })?;
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(db)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(db)?
            };
            for (repo_id, revision, rel) in &custody_rows {
                if !super::adoption::valid_relative_dir(repo_id, revision, rel)
                    || !super::restore::safe_relative(rel)
                {
                    return Err(Error::new(
                        "invalid_snapshot",
                        "snapshot contains an invalid custody relative_dir",
                    ));
                }
            }
            let replica_rows: Vec<(String, String, String)> = {
                let mut stmt = staged_conn
                    .prepare(
                        "SELECT c.repo_id, c.resolved_revision, r.relative_dir
                         FROM replicas r JOIN custody c ON c.plan_id = r.plan_id",
                    )
                    .map_err(|_| {
                        Error::new("invalid_snapshot", "snapshot is missing replicas table")
                    })?;
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(db)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(db)?
            };
            for (repo_id, revision, rel) in &replica_rows {
                if !super::adoption::valid_relative_dir(repo_id, revision, rel)
                    || !super::restore::safe_relative(rel)
                {
                    return Err(Error::new(
                        "invalid_snapshot",
                        "snapshot contains an invalid replica relative_dir",
                    ));
                }
            }
            let total_replicas: i64 = staged_conn
                .query_row("SELECT COUNT(*) FROM replicas", [], |r| r.get(0))
                .map_err(db)?;
            staged_conn.close().map_err(|(_, e)| db(e))?;
            staged.as_file().sync_all().map_err(io)?;
            (
                custody_rows.len() as u64,
                u64::try_from(total_replicas).unwrap_or(0),
            )
        };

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

        let connection = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(db)?;
        super::harden_sqlite(&connection)?;
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
            )
            .map_err(db)?;
        let catalog = super::Catalog {
            db: connection,
            _writer,
        };
        super::register::finish_pending(&catalog, config)?;
        let ownership = identities(&catalog, config)?;
        Ok(CatalogRestore {
            schema_version: 1,
            vault_id: ownership.vault_id,
            snapshot: canonical_snapshot,
            catalog_path: config.catalog_path.clone(),
            size_bytes,
            sha256: hash_sha256,
            custody_count,
            replica_count,
            network_contact: false,
            transfer_authorized: false,
        })
    })();
    if result.is_err() && !database.exists() {
        cleanup_created_dir(!catalog_dir_exists);
    }
    result
}

pub(super) fn canonical_managed_path(path: &Path) -> Result<PathBuf> {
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

pub(super) fn managed_overlap(candidate: &Path, config: &Config) -> Result<bool> {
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
    passphrase: Option<&[u8]>,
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
    let mut magic = [0u8; 8];
    let is_encrypted = {
        use std::io::Read;
        let mut f = staged.reopen().map_err(io)?;
        f.read_exact(&mut magic).is_ok() && &magic == ENC_MAGIC
    };
    if is_encrypted {
        use std::io::Write;
        let Some(pass) = passphrase else {
            return Err(Error::new(
                "passphrase_required",
                "snapshot is encrypted (MPENC001); provide --passphrase-file or --passphrase-env",
            ));
        };
        if size_bytes > MAX_ENCRYPTED_SNAPSHOT_BYTES {
            return Err(Error::new(
                "invalid_snapshot",
                "encrypted catalog snapshot exceeds 256 MiB limit",
            ));
        }
        let envelope = fs::read(staged.path()).map_err(io)?;
        let plaintext = decrypt_snapshot_bytes(&envelope, pass)?;
        let mut plain_temp = tempfile::NamedTempFile::new_in(stage_dir).map_err(io)?;
        plain_temp.write_all(&plaintext).map_err(io)?;
        plain_temp.as_file().sync_all().map_err(io)?;
        staged = plain_temp;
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
    if !matches!(version, 1..=12) {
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

        // Encrypted catalog backup + restore round-trip and tamper/passphrase checks.
        let pass_file = root.join("pass.txt");
        fs::write(&pass_file, "correct horse battery staple\n").unwrap();
        let pass = read_passphrase(Some(&pass_file), None).unwrap();
        assert_eq!(pass.as_slice(), b"correct horse battery staple");
        assert_eq!(
            read_passphrase(Some(&pass_file), Some("X"))
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(
            read_passphrase(None, None).unwrap_err().code,
            "passphrase_required"
        );
        let empty_pass = root.join("empty.txt");
        fs::write(&empty_pass, "\n").unwrap();
        assert_eq!(
            read_passphrase(Some(&empty_pass), None).unwrap_err().code,
            "invalid_passphrase"
        );
        let enc_snap = root.join("encrypted.mpenc");
        let enc_backup =
            backup_catalog_with_options(&config, &enc_snap, None, Some(&pass)).unwrap();
        assert!(enc_backup.encrypted);
        assert!(fs::read(&enc_snap).unwrap().starts_with(ENC_MAGIC));

        fs::remove_dir_all(&config.catalog_path).unwrap();
        assert_eq!(
            restore_catalog_snapshot_with_options(&config, &enc_snap, None, None, |_, _| {})
                .unwrap_err()
                .code,
            "passphrase_required"
        );
        assert_eq!(
            restore_catalog_snapshot_with_options(
                &config,
                &enc_snap,
                None,
                Some(b"wrong-pass"),
                |_, _| {}
            )
            .unwrap_err()
            .code,
            "decryption_failed"
        );
        let mut tampered = fs::read(&enc_snap).unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        let bad_snap = root.join("tampered.mpenc");
        fs::write(&bad_snap, &tampered).unwrap();
        assert_eq!(
            restore_catalog_snapshot_with_options(&config, &bad_snap, None, Some(&pass), |_, _| {})
                .unwrap_err()
                .code,
            "decryption_failed"
        );
        assert_eq!(
            decrypt_snapshot_bytes(b"short", &pass).unwrap_err().code,
            "decryption_failed"
        );
        // Missing passphrase file, directory passphrase path, unset env var, and bad header fields.
        assert_eq!(
            read_passphrase(Some(&root.join("no-pass.txt")), None)
                .unwrap_err()
                .code,
            "invalid_passphrase"
        );
        let pass_dir = root.join("pass-dir");
        fs::create_dir_all(&pass_dir).unwrap();
        assert_eq!(
            read_passphrase(Some(&pass_dir), None).unwrap_err().code,
            "invalid_passphrase"
        );
        assert_eq!(
            read_passphrase(None, Some("MODELPREPPER_MISSING_TEST_ENV_VAR_XYZ"))
                .unwrap_err()
                .code,
            "invalid_passphrase"
        );
        let mut bad_ver = fs::read(&enc_snap).unwrap();
        bad_ver[8] = 9;
        assert_eq!(
            decrypt_snapshot_bytes(&bad_ver, &pass).unwrap_err().code,
            "decryption_failed"
        );
        let mut bad_iter = fs::read(&enc_snap).unwrap();
        bad_iter[12..16].copy_from_slice(&5_u32.to_le_bytes());
        assert_eq!(
            decrypt_snapshot_bytes(&bad_iter, &pass).unwrap_err().code,
            "decryption_failed"
        );
        let mut bad_len = fs::read(&enc_snap).unwrap();
        bad_len.pop();
        assert_eq!(
            decrypt_snapshot_bytes(&bad_len, &pass).unwrap_err().code,
            "decryption_failed"
        );
        let mut bad_magic = fs::read(&enc_snap).unwrap();
        bad_magic[0] = b'X';
        assert_eq!(
            decrypt_snapshot_bytes(&bad_magic, &pass).unwrap_err().code,
            "decryption_failed"
        );
        let huge_pass = root.join("huge-pass.txt");
        fs::write(&huge_pass, vec![b'a'; (PASSPHRASE_FILE_CAP + 1) as usize]).unwrap();
        assert_eq!(
            read_passphrase(Some(&huge_pass), None).unwrap_err().code,
            "invalid_passphrase"
        );
        let crlf_pass = root.join("crlf.txt");
        fs::write(&crlf_pass, b"secret\r\n").unwrap();
        assert_eq!(
            read_passphrase(Some(&crlf_pass), None).unwrap().as_slice(),
            b"secret"
        );
        assert_eq!(
            restore_catalog_snapshot_with_options(
                &config,
                &enc_snap,
                Some(&"0".repeat(64)),
                Some(&pass),
                |_, _| {}
            )
            .unwrap_err()
            .code,
            "checksum_mismatch"
        );
        let enc_restored = restore_catalog_snapshot_with_options(
            &config,
            &enc_snap,
            Some(&enc_backup.sha256),
            Some(&pass),
            |_, _| {},
        )
        .unwrap();
        assert_eq!(enc_restored.vault_id, backup.vault_id);
        assert!(config.catalog_path.join("catalog.sqlite3").is_file());
        assert_eq!(
            backup_catalog_for(&config, &root.join("wv.sqlite3"), Some("wrong-vault"))
                .unwrap_err()
                .code,
            "vault_changed"
        );
        // Restore validation guards: sidecar suffix, directory, symlink, and overlapping path.
        assert_eq!(
            restore_catalog_snapshot_with_options(
                &config,
                &root.join("snap.sqlite3-wal"),
                None,
                None,
                |_, _| {}
            )
            .unwrap_err()
            .code,
            "invalid_snapshot"
        );
        let snap_dir = root.join("snap-dir");
        fs::create_dir_all(&snap_dir).unwrap();
        assert_eq!(
            restore_catalog_snapshot_with_options(&config, &snap_dir, None, None, |_, _| {})
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
        #[cfg(unix)]
        {
            let snap_link = root.join("snap-link.mpenc");
            std::os::unix::fs::symlink(&enc_snap, &snap_link).unwrap();
            assert_eq!(
                restore_catalog_snapshot_with_options(
                    &config,
                    &snap_link,
                    None,
                    Some(&pass),
                    |_, _| {}
                )
                .unwrap_err()
                .code,
                "unsafe_vault_path"
            );
        }
        let overlap_snap = config.catalog_path.join("inside.sqlite3");
        fs::write(&overlap_snap, b"x").unwrap();
        assert_eq!(
            restore_catalog_snapshot_with_options(&config, &overlap_snap, None, None, |_, _| {})
                .unwrap_err()
                .code,
            "overlapping_vault_paths"
        );
        fs::remove_file(&overlap_snap).unwrap();

        // Encrypted backup stages plaintext strictly inside catalog_path, not output dir.
        let clean_out = root.join("enc-clean");
        fs::create_dir_all(&clean_out).unwrap();
        let enc_only =
            backup_catalog_with_options(&config, &clean_out.join("cat.mpenc"), None, Some(&pass))
                .unwrap();
        assert!(enc_only.encrypted);
        assert_eq!(fs::read_dir(&clean_out).unwrap().count(), 1);

        // Bad snapshots (missing custody table or bad relative_dir) fail before creating
        // catalog.sqlite3 and clean up a newly created catalog directory.
        let fresh_cfg = Config::default_for(root.join("fresh-cat"), root.join("primary"));
        let bad_missing_custody = root.join("no-custody.sqlite3");
        {
            let plain = root.join("plain-src.sqlite3");
            let _ = backup_catalog_with_options(&config, &plain, None, None).unwrap();
            let conn = Connection::open(&plain).unwrap();
            conn.execute("DROP TABLE replicas", []).unwrap();
            conn.execute("DROP TABLE custody", []).unwrap();
            drop(conn);
            fs::copy(&plain, &bad_missing_custody).unwrap();
        }
        assert!(!fresh_cfg.catalog_path.exists());
        assert_eq!(
            restore_catalog_snapshot_with_options(
                &fresh_cfg,
                &bad_missing_custody,
                None,
                None,
                |_, _| {}
            )
            .unwrap_err()
            .code,
            "invalid_snapshot"
        );
        assert!(!fresh_cfg.catalog_path.exists());

        let bad_rel_snap = root.join("bad-rel.sqlite3");
        {
            let _ = backup_catalog_with_options(&config, &bad_rel_snap, None, None).unwrap();
            let conn = Connection::open(&bad_rel_snap).unwrap();
            conn.execute(
                "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest)
                 VALUES (?1, 'o/r', ?2, 'local-baseline', 'primary', '../../escape', '[]')",
                rusqlite::params!["a".repeat(64), "0".repeat(40)],
            )
            .unwrap();
        }
        assert_eq!(
            restore_catalog_snapshot_with_options(&fresh_cfg, &bad_rel_snap, None, None, |_, _| {})
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
        assert!(!fresh_cfg.catalog_path.exists());

        // Invalid replicas.relative_dir fails before publishing and cleans up created dir.
        let bad_rep_snap = root.join("bad-rep.sqlite3");
        {
            let _ = backup_catalog_with_options(&config, &bad_rep_snap, None, None).unwrap();
            let conn = Connection::open(&bad_rep_snap).unwrap();
            let pid = "b".repeat(64);
            conn.execute(
                "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest)
                 VALUES (?1, 'o/r', ?2, 'local-baseline', 'primary', ?3, '[]')",
                rusqlite::params![&pid, "0".repeat(40), format!("preserved/o/r/{}", "0".repeat(40))],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO replicas (plan_id, volume_label, relative_dir, manifest)
                 VALUES (?1, 'backup', '../../bad', '[]')",
                rusqlite::params![&pid],
            )
            .unwrap();
        }
        assert_eq!(
            restore_catalog_snapshot_with_options(&fresh_cfg, &bad_rep_snap, None, None, |_, _| {})
                .unwrap_err()
                .code,
            "invalid_snapshot"
        );
        assert!(!fresh_cfg.catalog_path.exists());

        #[cfg(unix)]
        {
            let sym_pass = root.join("sym-pass.txt");
            std::os::unix::fs::symlink(&crlf_pass, &sym_pass).unwrap();
            assert_eq!(
                read_passphrase(Some(&sym_pass), None).unwrap_err().code,
                "unsafe_vault_path"
            );
        }
    }
}

#[cfg(test)]
#[path = "tests/backup.rs"]
mod tests;
