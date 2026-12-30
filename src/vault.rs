//! Local catalog ownership and restartable volume initialization.
use crate::{
    Config, Error, Result,
    filesystem::{self, Purpose},
    writer_lock::WriterLock,
};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MARKER: &str = ".modelprepper-volume.json";
const PENDING: &str = ".modelprepper-volume.pending";

#[path = "vault/adopt.rs"]
mod adoption;
mod backup;
mod brief;
pub use brief::{Brief, brief};
mod cluster;
pub use cluster::{ClusterEntry, ClusterReport, cluster};
mod inspect;
pub use inspect::{
    GgufFile, GgufInspection, SafetensorsFile, SafetensorsInspection, TemplateFinding,
    inspect_gguf, inspect_safetensors,
};
pub(crate) use inspect::{inspect_gguf_file, lint_template_text};
mod interchange;
pub use interchange::{
    BagItExport, BagItVerification, DiffCopy, ProvenanceDiff, VaultDiff, export_bagit,
    import_bagit, vault_diff, verify_bagit,
};
mod scrub;
pub use scrub::{RepairReport, ScrubEntry, ScrubReport, repair, scrub};
mod signing;
pub use signing::{
    BUNDLE_SIG_NAME, BUNDLE_SIG_TMP, BundleSignatureReport, BundleSignatureVerifyReport,
    KeygenReport, OmsInspectionReport, SignatureAlgorithm, SignaturePolicy, TrustAnchorKey,
    TrustAnchorSet, inspect_oms_envelope, keygen, keygen_with_algorithm, load_trust_anchor,
    sign_bundle, sign_bundle_with_options, validate_expected_key_or_id_hex,
    verify_bundle_signature, verify_bundle_signature_with_options,
};
pub(crate) use signing::{
    compute_key_id, decode_hex, evaluate_policy_and_anchor, load_owner_keypair,
    verify_owner_signature,
};
pub(crate) use watch::unix_now as watch_unix_now;
mod view;
pub use view::{VIEW_MANIFEST, ViewExport, export_view};
mod parity;
pub use parity::{
    PARITY_SIDECAR, ParityCreateReport, ParityRepairReport, ParityReport, parity_create,
    parity_repair, parity_verify,
};
mod register;
pub(crate) use register::lock_settings;
pub use register::{VolumeRegistration, register_volume};
mod measurement;
pub use backup::{
    CatalogBackup, CatalogRestore, backup_catalog, backup_catalog_for, backup_catalog_with_options,
    read_passphrase, restore_catalog_snapshot, restore_catalog_snapshot_with_options,
    restore_catalog_snapshot_with_progress,
};
pub use measurement::PayloadReads;
mod grant;
pub(crate) mod keep;
pub(crate) mod lineup;
#[cfg(all(test, unix))]
#[path = "vault/tests/ownership.rs"]
mod ownership_tests;
pub(crate) mod replica_budget;
mod restore;
mod review;
mod seal;
mod setup;
pub(crate) use seal::checked_stage;
pub use setup::{Setup, setup, setup_with_backup};
mod collection;
pub(crate) mod discovery;
mod protect;
mod retention;
mod tool_links;
mod upstream;
mod watch;
pub use crate::filesystem::FilesystemRole;
pub use crate::verify::{Verification, VerifiedFile};
pub use adoption::{
    Adoption, Outcome, PROVENANCE_LOCAL_UPSTREAM, adopt, adopt_with_dedup, copy_local,
    copy_local_with_progress, verify_local, verify_local_with_progress,
};
pub(crate) use collection::{
    custody_matches, list_collections, read_collection, remove_collection, write_collection,
};
pub use grant::{Grant, current_grant, record_grant};
pub use protect::{
    ProtectChange, ProtectedPlan, ProtectedReport, protect_plan, protected_plans, unprotect_plan,
};
pub use restore::{
    BaselineImport, PROVENANCE_LOCAL_BASELINE, PROVENANCE_UNRECORDED, Rebuild, RecoveryPreview,
    Replica, ReplicaExpectation, ReplicaStop, SealedVerification, ToolReceipt, ToolRestore,
    import_baseline, keep_tools, keep_tools_with_progress, preview_recovery, rebuild,
    recover_missing, recover_missing_with_progress, replica, replica_for,
    replica_for_with_progress, restore_tools, restore_tools_with_progress, verify_sealed,
    verify_sealed_on_volume, verify_sealed_with_progress,
};
pub use retention::{
    RetentionEntry, RetentionMode, RetentionPolicy, RetentionPolicyView, RetentionPreviewReport,
    retention_preview,
};
#[cfg(test)]
pub(crate) use review::ProposalSummary;
pub use review::SourceReview;
pub use review::{
    AddPreview, Decision, Proposal, ProposalPage, decide, preview_add, proposals, propose,
    show_proposal,
};
pub use seal::{PROVENANCE_RANGED_HTTPS, Seal, SealStop, fetch, fetch_with_progress, seal_staged};
pub use tool_links::{
    PlanToolLink, ToolDependency, ToolLinkChange, ToolLinksReport, link_tools, tool_links,
    unlink_tools,
};
pub use upstream::{SourceIdentity, UpstreamEvent};
pub use watch::{WatchEntry, WatchReport, run_watches};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    schema_version: u32,
    vault_id: String,
    volume_id: String,
    label: String,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub payload_reads: PayloadReads,
    pub network_route: &'static str,
    pub schema_version: u32,
    pub state: String,
    pub vault_id: String,
    pub volumes: Vec<VolumeStatus>,
    pub preserved: Vec<PreservedCopy>,
    pub replicas: Vec<PreservedCopy>,
    /// Recorded losses of upstream access, open ones first. Local copies of these
    /// repositories are protected.
    pub upstream: Vec<UpstreamEvent>,
    /// Repositories with a gap in publisher history after bundle recovery.
    pub unknown_upstream_history: Vec<String>,
    /// Preserved revisions explicitly locked by the owner.
    pub protected: Vec<ProtectedPlan>,
    /// Recorded immutable Hub repository identities (`_id` and `createdAt`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_identities: Vec<SourceIdentity>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PreservedCopy {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub volume_label: String,
}

#[derive(Debug, Serialize)]
pub struct VolumeStatus {
    pub label: String,
    pub volume_id: String,
    pub path: PathBuf,
    pub state: &'static str,
    pub available_bytes: Option<u64>,
    pub filesystem: String,
    pub filesystem_role: FilesystemRole,
    pub read_only: bool,
}

impl VolumeStatus {
    /// Re-read the marker after long hashes and before changing files or catalog custody.
    fn require_identity(&self, vault_id: &str) -> Result<()> {
        match read_identity(&self.path.join(MARKER)) {
            Ok(identity)
                if identity.schema_version == 1
                    && identity.vault_id == vault_id
                    && identity.volume_id == self.volume_id
                    && identity.label == self.label =>
            {
                Ok(())
            }
            _ => Err(Error::new(
                "volume_unavailable",
                "reconnect the configured volume with its original identity",
            )),
        }
    }
}

struct Catalog {
    db: Connection,
    _writer: WriterLock,
}

struct CatalogIdentity {
    vault_id: String,
    state: String,
    volumes: Vec<(Identity, PathBuf)>,
}

fn io(error: std::io::Error) -> Error {
    Error::new("vault_io_failed", error.to_string())
}
fn db(error: rusqlite::Error) -> Error {
    Error::new("catalog_failed", error.to_string())
}

pub(crate) fn harden_sqlite(connection: &Connection) -> Result<()> {
    connection
        .set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(db)?;
    connection
        .execute_batch("PRAGMA trusted_schema=OFF;")
        .map_err(db)
}

/// Absolute paths are relative to the configuration file, never the caller's cwd.
pub fn locate(config: &Config, config_file: &Path) -> Result<Config> {
    // Verbatim Windows PathBuf joins normalize dots, so inspect input first.
    for path in std::iter::once(&config.catalog_path)
        .chain(config.volumes.iter().map(|v| &v.path))
        .chain(config.transfer.stage_path.iter())
    {
        if path
            .to_string_lossy()
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
        {
            return Err(Error::new(
                "unsafe_vault_path",
                "vault paths cannot contain dot segments",
            ));
        }
    }
    let config_file = fs::canonicalize(config_file).map_err(io)?;
    let base = config_file
        .parent()
        .ok_or_else(|| Error::new("invalid_config", "config has no parent directory"))?;
    let mut located = config.clone();
    if located.catalog_path.is_relative() {
        located.catalog_path = base.join(&located.catalog_path);
    }
    if let Some(stage) = &mut located.transfer.stage_path
        && stage.is_relative()
    {
        *stage = base.join(&*stage);
    }
    for volume in &mut located.volumes {
        if volume.path.is_relative() {
            volume.path = base.join(&volume.path);
        }
    }
    located.validate()?;
    validate_locations(&located)?;
    Ok(located)
}

fn validate_locations(config: &Config) -> Result<()> {
    #[cfg(windows)]
    if config.catalog_path.components().any(|component| matches!(component,
        std::path::Component::Prefix(prefix) if matches!(prefix.kind(), std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _)))) {
        return Err(Error::new("unsupported_catalog_filesystem", "UNC shares cannot hold the local SQLite catalog"));
    }
    let mut paths = vec![config.catalog_path.clone()];
    paths.extend(config.volumes.iter().map(|v| v.path.clone()));
    for path in &paths {
        if !path.is_absolute() || path.to_str().is_none() {
            return Err(Error::new(
                "unsafe_vault_path",
                "vault operations require absolute UTF-8 paths",
            ));
        }
        if path
            .to_str()
            .expect("checked UTF-8")
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
        {
            return Err(Error::new(
                "unsafe_vault_path",
                "vault paths cannot contain dot segments",
            ));
        }
        check_path(path)?;
    }
    for (index, path) in paths.iter().enumerate() {
        for other in &paths[index + 1..] {
            // Case and a Windows verbatim prefix name the same directory.
            if crate::config::paths_overlap(path, other) {
                return Err(Error::new(
                    "overlapping_vault_paths",
                    "catalog and volumes need separate, non-overlapping directories",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
pub(crate) fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(target_os = "macos")]
fn is_macos_system_symlink(path: &Path) -> bool {
    let expected: &[&str] = match path.to_str() {
        Some("/var") => &["private/var", "/private/var"],
        Some("/tmp") => &["private/tmp", "/private/tmp"],
        Some("/etc") => &["private/etc", "/private/etc"],
        _ => return false,
    };
    fs::read_link(path)
        .ok()
        .and_then(|target| target.to_str().map(|s| expected.contains(&s)))
        .unwrap_or(false)
}

pub(crate) fn check_path(path: &Path) -> Result<()> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, std::path::Component::Prefix(_)) {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_link_or_reparse(&metadata) {
                    #[cfg(target_os = "macos")]
                    if current != path && is_macos_system_symlink(&current) {
                        continue;
                    }
                    return Err(Error::new(
                        "unsafe_vault_path",
                        "symlinks and reparse points cannot own vault paths",
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(io(error)),
        }
    }
    Ok(())
}

pub(crate) fn only_entries(path: &Path, allowed: &[&str]) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(path).map_err(io)? {
        let entry = entry.map_err(io)?;
        if !allowed.iter().any(|name| entry.file_name() == *name) {
            return Err(Error::new(
                "directory_not_empty",
                "initialization never adopts unrelated files",
            ));
        }
    }
    Ok(())
}

fn open_catalog(config: &Config, create: bool) -> Result<Catalog> {
    open_catalog_mode(config, create, false, None)
}

/// Create a catalog from volume markers after the database file is gone.
/// Volumes may already hold preserved trees. Unrelated files are still refused.
fn open_recovered_catalog(config: &Config, expected: Option<&[Identity]>) -> Result<Catalog> {
    if config.catalog_path.join("catalog.sqlite3").exists() {
        return Err(Error::new(
            "catalog_exists",
            "catalog recovery is for a missing database",
        ));
    }
    open_catalog_mode(config, true, true, expected)
}

fn open_catalog_mode(
    config: &Config,
    create: bool,
    recover: bool,
    expected: Option<&[Identity]>,
) -> Result<Catalog> {
    if create && config.inspect_only {
        return Err(Error::new(
            "read_only",
            "inspection cannot create a catalog",
        ));
    }
    config.validate()?;
    validate_locations(config)?;
    filesystem::admit(&config.catalog_path, Purpose::Catalog)?;
    check_path(&config.catalog_path)?;
    let database = config.catalog_path.join("catalog.sqlite3");
    let new = !database.try_exists().map_err(io)?;
    if new && !create {
        return Err(Error::new(
            "vault_not_initialized",
            "initialize the vault before reading its catalog",
        ));
    }
    let volume_names: &[&str] = if recover {
        &[MARKER, PENDING, "preserved", ".modelprepper-adopt"]
    } else {
        &[]
    };
    if new {
        only_entries(&config.catalog_path, &["writer.lock"])?;
        for volume in &config.volumes {
            only_entries(&volume.path, volume_names)?;
        }
        fs::create_dir_all(&config.catalog_path).map_err(io)?;
    }
    let lock = config.catalog_path.join("writer.lock");
    check_path(&lock)?;
    check_path(&database)?;
    for sidecar in [
        "catalog.sqlite3-wal",
        "catalog.sqlite3-shm",
        "catalog.sqlite3-journal",
    ] {
        check_path(&config.catalog_path.join(sidecar))?;
    }
    let writer = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(lock)
        .map_err(io)?;
    let writer = WriterLock::acquire(writer)
        .map_err(|_| Error::new("writer_busy", "another process owns the vault writer lock"))?;
    // Re-check database and sidecar paths under the lock to prevent symlink TOCTOU.
    check_path(&database)?;
    for sidecar in [
        "catalog.sqlite3-wal",
        "catalog.sqlite3-shm",
        "catalog.sqlite3-journal",
    ] {
        check_path(&config.catalog_path.join(sidecar))?;
    }
    // Another process may have initialized this directory before we took the lock.
    let new = match fs::symlink_metadata(&database) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) {
                return Err(Error::new(
                    "unsafe_vault_path",
                    "vault paths cannot follow symlinks or reparse points",
                ));
            }
            false
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => return Err(io(error)),
    };
    if new && !create {
        return Err(Error::new(
            "vault_not_initialized",
            "initialize the vault before reading its catalog",
        ));
    }
    if recover && !new {
        return Err(Error::new(
            "catalog_exists",
            "catalog recovery is for a missing database",
        ));
    }
    if new {
        only_entries(&config.catalog_path, &["writer.lock"])?;
        for volume in &config.volumes {
            check_path(&volume.path)?;
            only_entries(&volume.path, volume_names)?;
        }
    }
    // Validate every marker before SQLite creates the destination. A failed
    // mount check can then be retried at the same catalog path.
    let recovered = if recover {
        let markers = recovered_identities(config)?;
        if expected.is_some_and(|shown| shown != markers) {
            return Err(Error::new(
                "recovery_changed",
                "Volume identities changed. Preview recovery again.",
            ));
        }
        Some(markers)
    } else {
        None
    };
    if new {
        let staged = tempfile::NamedTempFile::new_in(&config.catalog_path).map_err(io)?;
        {
            let staged_conn =
                Connection::open_with_flags(staged.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
                    .map_err(db)?;
            harden_sqlite(&staged_conn)?;
            staged_conn
                .execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
                .map_err(db)?;
            staged_conn
                .execute_batch(
                    "BEGIN IMMEDIATE; CREATE TABLE vault (id TEXT PRIMARY KEY, state TEXT NOT NULL); CREATE TABLE volumes (label TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, path TEXT NOT NULL UNIQUE); PRAGMA user_version=1;",
                )
                .map_err(db)?;
            let vault_id = recovered
                .as_ref()
                .map(|rows| rows[0].vault_id.clone())
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let state = if recover { "ready" } else { "initializing" };
            staged_conn
                .execute(
                    "INSERT INTO vault VALUES (?1, ?2)",
                    params![vault_id, state],
                )
                .map_err(db)?;
            for volume in &config.volumes {
                let path = volume
                    .path
                    .to_str()
                    .ok_or_else(|| Error::new("unsafe_vault_path", "vault paths must be UTF-8"))?;
                let volume_id = recovered
                    .as_ref()
                    .and_then(|rows| rows.iter().find(|row| row.label == volume.label))
                    .map(|row| row.volume_id.clone())
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                staged_conn
                    .execute(
                        "INSERT INTO volumes VALUES (?1, ?2, ?3)",
                        params![volume.label, volume_id, path],
                    )
                    .map_err(db)?;
            }
            staged_conn.execute_batch("COMMIT;").map_err(db)?;
            migrate_catalog_schema(&staged_conn, 1)?;
        }
        staged.as_file().sync_all().map_err(io)?;
        staged.persist_noclobber(&database).map_err(|error| {
            if error.error.kind() == std::io::ErrorKind::AlreadyExists {
                Error::new("catalog_exists", "catalog already exists")
            } else {
                io(error.error)
            }
        })?;
        sync_directory(&config.catalog_path)?;
        let connection =
            Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(db)?;
        harden_sqlite(&connection)?;
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
            )
            .map_err(db)?;
        return Ok(Catalog {
            db: connection,
            _writer: writer,
        });
    }
    let flags = if config.inspect_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let connection = Connection::open_with_flags(database, flags).map_err(db)?;
    harden_sqlite(&connection)?;
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(db)?;
    if config.inspect_only {
        if matches!(version, 1..=11) {
            return Err(Error::new(
                "catalog_upgrade_required",
                "Back up the catalog and upgrade it outside the inspection session.",
            ));
        }
        if version == 12 {
            return Ok(Catalog {
                db: connection,
                _writer: writer,
            });
        }
    }
    if !matches!(version, 1..=12) {
        return Err(Error::new(
            "unsupported_catalog_schema",
            "catalog schema is not supported",
        ));
    }
    connection
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
        .map_err(db)?;
    migrate_catalog_schema(&connection, version)?;
    let catalog = Catalog {
        db: connection,
        _writer: writer,
    };
    register::finish_pending(&catalog, config)?;
    Ok(catalog)
}

pub(crate) fn migrate_catalog_schema(connection: &Connection, version: u32) -> Result<()> {
    if version < 2 {
        connection.execute_batch("BEGIN IMMEDIATE;
            CREATE TABLE proposals (
                id TEXT PRIMARY KEY CHECK(length(id)=64),
                document TEXT NOT NULL,
                observed_available_bytes TEXT NOT NULL,
                decision TEXT NOT NULL DEFAULT 'pending' CHECK(decision IN ('pending','approved','rejected')),
                created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                decided_at INTEGER,
                CHECK((decision='pending' AND decided_at IS NULL) OR (decision!='pending' AND decided_at IS NOT NULL))
            );
            PRAGMA user_version=2;
            COMMIT;").map_err(db)?;
    }
    if version < 3 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS custody (
                plan_id TEXT PRIMARY KEY CHECK(length(plan_id)=64),
                repo_id TEXT NOT NULL,
                resolved_revision TEXT NOT NULL CHECK(length(resolved_revision)=40),
                provenance TEXT NOT NULL,
                volume_label TEXT NOT NULL,
                relative_dir TEXT NOT NULL,
                manifest TEXT NOT NULL
            );
            PRAGMA user_version=3;
            COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 4 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS grants (
                plan_id TEXT PRIMARY KEY CHECK(length(plan_id)=64),
                document TEXT NOT NULL,
                recorded_at INTEGER NOT NULL DEFAULT (unixepoch())
            );
            PRAGMA user_version=4;
            COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 5 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS replicas (
                plan_id TEXT NOT NULL CHECK(length(plan_id)=64),
                volume_label TEXT NOT NULL,
                relative_dir TEXT NOT NULL,
                manifest TEXT NOT NULL,
                PRIMARY KEY (plan_id, volume_label)
            );
            PRAGMA user_version=5;
            COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 6 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS period_charges (
                period_start TEXT NOT NULL,
                plan_id TEXT NOT NULL CHECK(length(plan_id)=64),
                payload_bytes INTEGER NOT NULL CHECK(payload_bytes >= 0),
                PRIMARY KEY (period_start, plan_id)
            );
            PRAGMA user_version=6;
            COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 7 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS collections (
                name TEXT PRIMARY KEY CHECK(length(name) BETWEEN 1 AND 80),
                replica TEXT CHECK(replica IS NULL OR length(replica) BETWEEN 1 AND 64)
            );
            CREATE TABLE IF NOT EXISTS collection_ceilings (
                name TEXT NOT NULL REFERENCES collections(name) ON DELETE CASCADE,
                ordinal INTEGER NOT NULL CHECK(ordinal >= 0 AND ordinal < 9),
                category TEXT NOT NULL CHECK(category IN ('text','coding','vision','image_generation','video_generation','speech_to_text','text_to_speech','embeddings','reference')),
                bytes INTEGER NOT NULL CHECK(bytes >= 0),
                PRIMARY KEY (name, category),
                UNIQUE (name, ordinal)
            );
            CREATE TABLE IF NOT EXISTS collection_entries (
                name TEXT NOT NULL REFERENCES collections(name) ON DELETE CASCADE,
                position INTEGER NOT NULL CHECK(position >= 0 AND position < 100),
                repo_id TEXT NOT NULL CHECK(length(repo_id) > 0),
                revision TEXT NOT NULL CHECK(length(revision) > 0),
                note TEXT NOT NULL CHECK(length(note) <= 200),
                representation TEXT CHECK(representation IS NULL OR representation IN ('original-required','original-preferred','selected-derivative')),
                base_repo TEXT,
                base_revision TEXT,
                evaluation_source TEXT,
                evaluation_name TEXT,
                evaluation_value TEXT,
                evidence TEXT CHECK(evidence IS NULL OR evidence IN ('present','missing')),
                provenance TEXT CHECK(provenance IS NULL OR (length(provenance) BETWEEN 1 AND 200)),
                PRIMARY KEY (name, position),
                UNIQUE (name, repo_id, revision),
                CHECK(base_revision IS NULL OR base_repo IS NOT NULL),
                CHECK(
                    (evaluation_source IS NULL AND evaluation_name IS NULL AND evaluation_value IS NULL)
                    OR (evaluation_source IS NOT NULL AND evaluation_name IS NOT NULL AND evaluation_value IS NOT NULL)
                )
            );
            CREATE TABLE IF NOT EXISTS collection_entry_categories (
                name TEXT NOT NULL,
                position INTEGER NOT NULL,
                ordinal INTEGER NOT NULL CHECK(ordinal >= 0 AND ordinal < 9),
                category TEXT NOT NULL CHECK(category IN ('text','coding','vision','image_generation','video_generation','speech_to_text','text_to_speech','embeddings','reference')),
                PRIMARY KEY (name, position, category),
                UNIQUE (name, position, ordinal),
                FOREIGN KEY (name, position) REFERENCES collection_entries(name, position) ON DELETE CASCADE
            );
            PRAGMA user_version=7;
            COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 8 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS upstream_events (
                repo_id TEXT NOT NULL CHECK(length(repo_id) > 0),
                requested_revision TEXT NOT NULL CHECK(length(requested_revision) > 0),
                kind TEXT NOT NULL CHECK(kind IN ('repository_unavailable','revision_missing','access_restricted')),
                first_seen INTEGER NOT NULL CHECK(first_seen >= 0),
                last_seen INTEGER NOT NULL CHECK(last_seen >= first_seen),
                observations INTEGER NOT NULL CHECK(observations >= 1),
                cleared_at INTEGER CHECK(cleared_at IS NULL OR cleared_at >= last_seen),
                detail TEXT NOT NULL CHECK(length(detail) <= 300),
                PRIMARY KEY (repo_id, requested_revision, kind)
            );
            PRAGMA user_version=8;
            COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 9 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS payload_reads (
                period_start TEXT NOT NULL,
                plan_id TEXT NOT NULL CHECK(length(plan_id)=64),
                body_bytes INTEGER NOT NULL CHECK(body_bytes >= 0),
                pending INTEGER NOT NULL CHECK(pending >= 0),
                PRIMARY KEY (period_start, plan_id)
             ) STRICT;
             PRAGMA user_version=9;
             COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 10 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS plan_tool_links (
                model_plan_id TEXT NOT NULL CHECK(length(model_plan_id)=64),
                tool_plan_id TEXT NOT NULL CHECK(length(tool_plan_id)=64),
                note TEXT NOT NULL DEFAULT '' CHECK(length(note) <= 200),
                linked_at INTEGER NOT NULL DEFAULT (unixepoch()),
                PRIMARY KEY (model_plan_id, tool_plan_id),
                CHECK(model_plan_id != tool_plan_id),
                FOREIGN KEY (model_plan_id) REFERENCES custody(plan_id) ON DELETE RESTRICT,
                FOREIGN KEY (tool_plan_id) REFERENCES custody(plan_id) ON DELETE RESTRICT
             ) STRICT;
             PRAGMA user_version=10;
             COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 11 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS protected_plans (
                plan_id TEXT PRIMARY KEY CHECK(length(plan_id)=64),
                reason TEXT NOT NULL DEFAULT '' CHECK(length(reason) <= 200),
                protected_at INTEGER NOT NULL DEFAULT (unixepoch()),
                FOREIGN KEY (plan_id) REFERENCES custody(plan_id) ON DELETE RESTRICT
             ) STRICT;
             PRAGMA user_version=11;
             COMMIT;",
            )
            .map_err(db)?;
    }
    if version < 12 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS source_identities (
                repo_key TEXT PRIMARY KEY CHECK(length(repo_key) > 0),
                repo_id TEXT NOT NULL CHECK(length(repo_id) > 0),
                hub_repo_id TEXT CHECK(hub_repo_id IS NULL OR length(hub_repo_id) = 24),
                hub_created_at TEXT CHECK(hub_created_at IS NULL OR length(hub_created_at) <= 64),
                updated_at INTEGER NOT NULL CHECK(updated_at >= 0)
             ) STRICT;
             CREATE TABLE upstream_events_v12 (
                repo_id TEXT NOT NULL CHECK(length(repo_id) > 0),
                requested_revision TEXT NOT NULL CHECK(length(requested_revision) > 0),
                kind TEXT NOT NULL CHECK(kind IN ('repository_unavailable','revision_missing','access_restricted','repository_replaced')),
                first_seen INTEGER NOT NULL CHECK(first_seen >= 0),
                last_seen INTEGER NOT NULL CHECK(last_seen >= first_seen),
                observations INTEGER NOT NULL CHECK(observations >= 1),
                cleared_at INTEGER CHECK(cleared_at IS NULL OR cleared_at >= last_seen),
                detail TEXT NOT NULL CHECK(length(detail) <= 300),
                PRIMARY KEY (repo_id, requested_revision, kind)
             );
             INSERT INTO upstream_events_v12 (repo_id, requested_revision, kind, first_seen, last_seen, observations, cleared_at, detail)
                SELECT repo_id, requested_revision, kind, first_seen, last_seen, observations, cleared_at, detail FROM upstream_events;
             DROP TABLE upstream_events;
             ALTER TABLE upstream_events_v12 RENAME TO upstream_events;
             CREATE TABLE IF NOT EXISTS verification_history (
                copy_kind TEXT NOT NULL CHECK(copy_kind IN ('custody','replica')),
                plan_id TEXT NOT NULL CHECK(length(plan_id) = 64),
                volume_label TEXT NOT NULL CHECK(length(volume_label) > 0),
                last_verified_at INTEGER NOT NULL CHECK(last_verified_at >= 0),
                status TEXT NOT NULL CHECK(status IN ('verified','damaged')),
                detail TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (copy_kind, plan_id, volume_label)
             ) STRICT;
             PRAGMA user_version=12;
             COMMIT;",
            )
            .map_err(db)?;
    }
    Ok(())
}

fn recovered_identities(config: &Config) -> Result<Vec<Identity>> {
    let mut vault_id = None;
    let mut volume_ids = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for volume in &config.volumes {
        let marker = volume.path.join(MARKER);
        if !marker.is_file() {
            return Err(Error::new(
                "volume_identity_missing",
                "catalog recovery needs each volume marker; a missing disk is not adopted",
            ));
        }
        let identity = read_identity(&marker)?;
        if identity.schema_version != 1 || identity.label != volume.label {
            return Err(Error::new(
                "volume_identity_mismatch",
                "volume marker does not match this configuration",
            ));
        }
        Uuid::parse_str(&identity.vault_id)
            .map_err(|_| Error::new("invalid_volume_identity", "volume identity is invalid"))?;
        let volume_id = Uuid::parse_str(&identity.volume_id)
            .map_err(|_| Error::new("invalid_volume_identity", "volume identity is invalid"))?;
        if !volume_ids.insert(volume_id) {
            return Err(Error::new(
                "volume_identity_mismatch",
                "multiple volume markers name the same volume UUID",
            ));
        }
        if let Some(seen) = &vault_id {
            if seen != &identity.vault_id {
                return Err(Error::new(
                    "volume_identity_mismatch",
                    "volume markers name different vaults",
                ));
            }
        } else {
            vault_id = Some(identity.vault_id.clone());
        }
        rows.push(identity);
    }
    Ok(rows)
}

fn identities(catalog: &Catalog, config: &Config) -> Result<CatalogIdentity> {
    let (vault_id, state): (String, String) = catalog
        .db
        .query_row("SELECT id, state FROM vault", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(db)?;
    Uuid::parse_str(&vault_id)
        .map_err(|_| Error::new("invalid_catalog", "invalid vault identity"))?;
    if !matches!(state.as_str(), "initializing" | "ready") {
        return Err(Error::new("invalid_catalog", "unknown vault state"));
    }
    let mut query = catalog
        .db
        .prepare("SELECT label, id, path FROM volumes ORDER BY label")
        .map_err(db)?;
    let rows = query
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(db)?;
    let mut result = Vec::new();
    for row in rows {
        let (label, volume_id, path) = row.map_err(db)?;
        Uuid::parse_str(&volume_id)
            .map_err(|_| Error::new("invalid_catalog", "invalid volume identity"))?;
        let path = PathBuf::from(path);
        if !config
            .volumes
            .iter()
            .any(|v| v.label == label && v.path == path)
        {
            return Err(Error::new(
                "volume_configuration_changed",
                "configured volume differs from catalog ownership",
            ));
        }
        result.push((
            Identity {
                schema_version: 1,
                vault_id: vault_id.clone(),
                volume_id,
                label,
            },
            path,
        ));
    }
    if result.len() != config.volumes.len() {
        return Err(Error::new(
            "volume_configuration_changed",
            "configured volumes differ from catalog ownership",
        ));
    }
    Ok(CatalogIdentity {
        vault_id,
        state,
        volumes: result,
    })
}

fn read_identity(path: &Path) -> Result<Identity> {
    check_path(path)?;
    serde_json::from_str(&crate::cli::read_text(path)?).map_err(|_| {
        Error::new(
            "invalid_volume_identity",
            "volume identity is invalid or incomplete",
        )
    })
}

pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path).map_err(io)?.sync_all().map_err(io)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn create_dir_all_synced(root_existing: &Path, target: &Path) -> Result<()> {
    let rel = target.strip_prefix(root_existing).map_err(|_| {
        Error::new(
            "unsafe_vault_path",
            "vault directory creation cannot escape root",
        )
    })?;
    let mut current = root_existing.to_path_buf();
    for comp in rel.components() {
        let std::path::Component::Normal(part) = comp else {
            return Err(Error::new(
                "unsafe_vault_path",
                "vault directory path contains an unsafe component",
            ));
        };
        let parent = current.clone();
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_link_or_reparse(&meta) || !meta.is_dir() {
                    return Err(Error::new(
                        "unsafe_vault_path",
                        "vault directory path cannot follow a link or non-directory",
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Ok(()) => sync_directory(&parent)?,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        let meta = fs::symlink_metadata(&current).map_err(io)?;
                        if is_link_or_reparse(&meta) || !meta.is_dir() {
                            return Err(Error::new(
                                "unsafe_vault_path",
                                "vault directory path cannot follow a link or non-directory",
                            ));
                        }
                    }
                    Err(error) => return Err(io(error)),
                }
            }
            Err(error) => return Err(io(error)),
        }
    }
    sync_directory(&current)
}

pub fn initialize(config: &Config) -> Result<Status> {
    let catalog = open_catalog(config, true)?;
    let CatalogIdentity { state, volumes, .. } = identities(&catalog, config)?;
    if state == "initializing" {
        // Preflight every disk before adopting any of them.
        for (identity, path) in &volumes {
            filesystem::admit(path, Purpose::Payload)?;
            check_path(path)?;
            only_entries(path, &[MARKER, PENDING])?;
            let expected_bytes = serde_json::to_vec(identity)
                .map_err(|e| Error::new("output_failed", e.to_string()))?;
            let pending_path = path.join(PENDING);
            if let Ok(meta) = fs::symlink_metadata(&pending_path)
                && !is_link_or_reparse(&meta)
                && meta.is_file()
                && (meta.len() as usize) < expected_bytes.len()
                && let Ok(raw) = fs::read(&pending_path)
                && raw.len() < expected_bytes.len()
                && expected_bytes.starts_with(&raw)
            {
                fs::remove_file(&pending_path).map_err(io)?;
            }
            for name in [MARKER, PENDING] {
                if path.join(name).exists() && read_identity(&path.join(name))? != *identity {
                    return Err(Error::new(
                        "volume_identity_mismatch",
                        "volume belongs to another vault or disk",
                    ));
                }
            }
        }
        for (identity, path) in &volumes {
            fs::create_dir_all(path).map_err(io)?;
            let marker = path.join(MARKER);
            if marker.exists() && read_identity(&marker)? != *identity {
                return Err(Error::new(
                    "volume_identity_mismatch",
                    "volume identity changed during initialization",
                ));
            }
            if !marker.exists() {
                let pending = path.join(PENDING);
                if !pending.exists() {
                    let bytes = serde_json::to_vec(identity)
                        .map_err(|e| Error::new("output_failed", e.to_string()))?;
                    let mut file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&pending)
                        .map_err(io)?;
                    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
                        drop(file);
                        let _ = fs::remove_file(&pending);
                        return Err(io(error));
                    }
                }
                fs::rename(&pending, &marker).map_err(io)?;
                sync_directory(path)?;
            }
        }
        catalog
            .db
            .execute("UPDATE vault SET state='ready'", [])
            .map_err(db)?;
    }
    report(&catalog, config)
}

/// Recorded custody and replica payload on the default volume.
pub fn stored_bytes(config: &Config) -> Result<u64> {
    restore::volume_usage(
        &open_catalog(config, false)?,
        &config.storage.default_volume,
        None,
    )
}

/// The dashboard is a single catalog observation. It does not open model files,
/// contact a publisher or ask the OS scheduler about live jobs.
#[derive(Debug, Serialize)]
pub struct Overview {
    #[serde(flatten)]
    pub status: Status,
    pub summary: Summary,
}

impl std::ops::Deref for Overview {
    type Target = Status;
    fn deref(&self) -> &Status {
        &self.status
    }
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub open_alerts: usize,
    pub originals: usize,
    pub protected_originals: usize,
    pub backup_copies: usize,
    pub originals_without_backup: usize,
    #[serde(default)]
    pub unverified_copies: usize,
    #[serde(default)]
    pub damaged_copies: usize,
    pub default_volume: String,
    pub recorded_bytes: Option<u64>,
    pub storage_limit_bytes: u64,
    pub watch_count: usize,
    pub download_window_utc: String,
    pub check_frequency: &'static str,
    pub timer_installed: Option<bool>,
    pub next_run: Option<String>,
    pub automatic_expiration: bool,
}

pub fn overview(config: &Config) -> Result<Overview> {
    let catalog = open_catalog(config, false)?;
    let status = report(&catalog, config)?;
    let volume = &config.storage.default_volume;
    let backed: BTreeSet<_> = status.replicas.iter().map(|copy| &copy.plan_id).collect();
    let has_history_table: bool = catalog
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='verification_history')",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    let (unverified_copies, damaged_copies) = if has_history_table {
        let total_copies = (status.preserved.len() + status.replicas.len()) as i64;
        let (verified_count, damaged_count): (i64, i64) = catalog
            .db
            .query_row(
                "SELECT COALESCE(SUM(status = 'verified'), 0), COALESCE(SUM(status = 'damaged'), 0)
                 FROM verification_history",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db)?;
        (
            (total_copies - verified_count - damaged_count).max(0) as usize,
            damaged_count.max(0) as usize,
        )
    } else {
        (0, 0)
    };
    let summary = Summary {
        open_alerts: status.upstream.iter().filter(|e| e.open).count(),
        originals: status.preserved.len(),
        protected_originals: status.protected.len(),
        backup_copies: status.replicas.len(),
        originals_without_backup: status
            .preserved
            .iter()
            .filter(|copy| !backed.contains(&copy.plan_id))
            .count(),
        unverified_copies,
        damaged_copies,
        default_volume: volume.clone(),
        recorded_bytes: restore::volume_usage(&catalog, volume, None).ok(),
        storage_limit_bytes: config.storage.max_stored_bytes,
        watch_count: config.watches.len(),
        download_window_utc: config.schedule.download_window_utc.clone(),
        check_frequency: crate::schedule::Frequency::parse(&config.schedule.frequency)?.as_str(),
        timer_installed: None,
        next_run: None,
        automatic_expiration: false,
    };
    Ok(Overview { status, summary })
}

/// Hold the existing catalog writer until a reviewed setting has been saved.
pub(crate) fn lock_reviewed_settings(
    config: &Config,
    path: &Path,
    expected: &str,
) -> Result<WriterLock> {
    let located = locate(config, path)?;
    let catalog = open_catalog(&located, false)?;
    let owner = identities(&catalog, &located)?;
    if owner.vault_id != expected || owner.state != "ready" {
        return Err(Error::new(
            "settings_changed",
            "The vault changed. Review the settings again.",
        ));
    }
    Ok(catalog._writer)
}

/// Current publisher access alerts, with replica counts for the whole repository.
#[derive(Debug, Serialize)]
pub struct Alerts {
    pub schema_version: u32,
    pub vault_id: String,
    pub open_count: usize,
    pub alerts: Vec<UpstreamEvent>,
    pub unknown_upstream_history: Vec<String>,
}

pub fn alerts(config: &Config) -> Result<Alerts> {
    let catalog = open_catalog(config, false)?;
    let vault_id = identities(&catalog, config)?.vault_id;
    let mut alerts = upstream::events(&catalog)?;
    alerts.retain(|event| event.open);
    Ok(Alerts {
        schema_version: 1,
        vault_id,
        open_count: alerts.len(),
        alerts,
        unknown_upstream_history: upstream::gaps(&catalog.db)?,
    })
}

pub(crate) struct CustodyLocator {
    pub bundle_dir: PathBuf,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub file_paths: Vec<String>,
}

/// Look up one mounted custody copy strictly read-only (`inspect_only`).
pub(crate) fn custody_locator(config: &Config, plan_id: &str) -> Result<CustodyLocator> {
    let mut ro = config.clone();
    ro.inspect_only = true;
    let catalog = open_catalog(&ro, false)?;
    let status = report(&catalog, &ro)?;
    let (volume_label, repo_id, resolved_revision, relative_dir, provenance, manifest_json): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = catalog
        .db
        .query_row(
            "SELECT volume_label, repo_id, resolved_revision, relative_dir, provenance, manifest
             FROM custody WHERE plan_id = ?1",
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
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => {
                Error::new("plan_not_found", format!("no custody record for {plan_id}"))
            }
            other => db(other),
        })?;
    let volume = status
        .volumes
        .iter()
        .find(|v| v.label == volume_label)
        .ok_or_else(|| {
            Error::new(
                "volume_unavailable",
                format!("volume {volume_label} is not configured"),
            )
        })?;
    if volume.state != "mounted" {
        return Err(Error::new(
            "volume_unavailable",
            format!("volume {volume_label} is {}", volume.state),
        ));
    }
    let volume_path = ro
        .volumes
        .iter()
        .find(|v| v.label == volume_label)
        .ok_or_else(|| Error::new("volume_unavailable", "volume path missing"))?
        .path
        .clone();
    let bundle_dir =
        scrub::validated_bundle_dir(&volume_path, &repo_id, &resolved_revision, &relative_dir)?;
    let bundle_path = bundle_dir.join(seal::BUNDLE_NAME);
    let file_paths: Vec<String> = if bundle_path.is_file() {
        let bundle = seal::read_published_bundle(&bundle_path)?;
        bundle.files.into_iter().map(|f| f.path).collect()
    } else {
        #[derive(serde::Deserialize)]
        struct Entry {
            path: String,
        }
        let entries: Vec<Entry> = serde_json::from_str(&manifest_json)
            .map_err(|_| Error::new("invalid_manifest", "catalog manifest JSON is malformed"))?;
        let mut names = Vec::with_capacity(entries.len());
        for entry in entries {
            crate::validation::validate_file_path(&entry.path)?;
            names.push(entry.path);
        }
        names.sort();
        names
    };
    Ok(CustodyLocator {
        bundle_dir,
        repo_id,
        resolved_revision,
        provenance,
        file_paths,
    })
}

pub fn status(config: &Config) -> Result<Status> {
    report(&open_catalog(config, false)?, config)
}

fn report(catalog: &Catalog, config: &Config) -> Result<Status> {
    let CatalogIdentity {
        vault_id,
        state,
        volumes,
    } = identities(catalog, config)?;
    let reports = volumes
        .into_iter()
        .map(|(identity, path)| volume_status(identity, path))
        .collect::<Result<_>>()?;
    Ok(Status {
        payload_reads: measurement::totals(&catalog.db)?,
        network_route: crate::network::label(config.proxy()),
        schema_version: 1,
        state,
        vault_id,
        volumes: reports,
        preserved: preserved_copies(catalog, None)?,
        replicas: replica_copies(catalog)?,
        upstream: upstream::events(catalog)?,
        unknown_upstream_history: upstream::gaps(&catalog.db)?,
        protected: protect::list_locked(catalog)?,
        source_identities: upstream::identities(catalog)?,
    })
}

fn volume_status(identity: Identity, path: PathBuf) -> Result<VolumeStatus> {
    let marker = path.join(MARKER);
    let placement = if path.exists() {
        Some(filesystem::classify(&path)?)
    } else {
        None
    };
    let (condition, available_bytes) = if !path.exists() {
        ("offline", None)
    } else if !marker.exists() {
        ("identity_missing", None)
    } else if read_identity(&marker)? != identity {
        ("identity_mismatch", None)
    } else {
        ("mounted", Some(fs4::available_space(&path).map_err(io)?))
    };
    let (filesystem, filesystem_role, read_only) = match placement {
        Some(placement) => (placement.kind, placement.role, placement.read_only),
        None => ("unmeasured".into(), FilesystemRole::Unmeasured, false),
    };
    Ok(VolumeStatus {
        label: identity.label,
        volume_id: identity.volume_id,
        path,
        state: condition,
        filesystem,
        filesystem_role,
        read_only,
        available_bytes,
    })
}

fn replica_copies(catalog: &Catalog) -> Result<Vec<PreservedCopy>> {
    let mut query = catalog
        .db
        .prepare(
            "SELECT custody.repo_id, custody.resolved_revision, custody.provenance, replicas.volume_label, custody.plan_id
             FROM replicas JOIN custody ON custody.plan_id = replicas.plan_id
             ORDER BY custody.repo_id, custody.resolved_revision, replicas.volume_label, custody.plan_id",
        )
        .map_err(db)?;
    let rows = query
        .query_map([], |row| {
            Ok(PreservedCopy {
                repo_id: row.get(0)?,
                resolved_revision: row.get(1)?,
                provenance: row.get(2)?,
                volume_label: row.get(3)?,
                plan_id: row.get(4)?,
            })
        })
        .map_err(db)?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(db)
}

fn preserved_copies(catalog: &Catalog, plan: Option<&str>) -> Result<Vec<PreservedCopy>> {
    let mut query = catalog
        .db
        .prepare(
            "SELECT repo_id, resolved_revision, provenance, volume_label, plan_id FROM custody WHERE (?1 IS NULL OR plan_id = ?1) ORDER BY repo_id, resolved_revision, volume_label, plan_id",
        )
        .map_err(db)?;
    let rows = query
        .query_map([plan], |row| {
            Ok(PreservedCopy {
                repo_id: row.get(0)?,
                resolved_revision: row.get(1)?,
                provenance: row.get(2)?,
                volume_label: row.get(3)?,
                plan_id: row.get(4)?,
            })
        })
        .map_err(db)?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(db)
}

/// Lowercase SHA-256 hex strings recorded for upstream-verified local copies.
pub fn preserved_digests(config: &Config) -> Result<BTreeSet<String>> {
    let catalog = open_catalog(config, false)?;
    let mut query = catalog
        .db
        .prepare("SELECT manifest FROM custody")
        .map_err(db)?;
    let rows = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db)?;
    let mut digests = BTreeSet::new();
    for row in rows {
        let manifest = row.map_err(db)?;
        let files: Vec<serde_json::Value> = serde_json::from_str(&manifest)
            .map_err(|_| Error::new("invalid_catalog", "custody manifest is invalid"))?;
        for file in files {
            if let Some(value) = file.get("sha256").and_then(serde_json::Value::as_str) {
                digests.insert(value.to_ascii_lowercase());
            }
        }
    }
    Ok(digests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_validate_identity_and_catalog_open_guards_cover_edge_branches() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let cfg_file = root.join("config.toml");
        fs::write(&cfg_file, b"").unwrap();

        // Relative catalog, volume, and stage paths resolve against config_file's parent.
        let mut rel = Config::default_for(PathBuf::from("rel-cat"), PathBuf::from("rel-vol"));
        rel.transfer.stage_path = Some(PathBuf::from("rel-stage"));
        let located = locate(&rel, &cfg_file).unwrap();
        assert_eq!(located.catalog_path, root.join("rel-cat"));
        assert_eq!(located.volumes[0].path, root.join("rel-vol"));
        assert_eq!(
            located.transfer.stage_path.as_deref(),
            Some(root.join("rel-stage").as_path())
        );

        // Dot segments anywhere in catalog, volume, or stage fail closed before canonicalize.
        for bad_stage in ["stage/./sub", "stage/../escape"] {
            let mut bad = rel.clone();
            bad.transfer.stage_path = Some(PathBuf::from(bad_stage));
            assert_eq!(
                locate(&bad, &cfg_file).unwrap_err().code,
                "unsafe_vault_path"
            );
        }
        assert_eq!(
            validate_locations(&rel).unwrap_err().code,
            "unsafe_vault_path"
        );
        let mut dot_abs = Config::default_for(
            root.join("cat"),
            PathBuf::from(format!("{}/./vol", root.display())),
        );
        assert_eq!(
            validate_locations(&dot_abs).unwrap_err().code,
            "unsafe_vault_path"
        );
        dot_abs.volumes[0].path = root.join("vol");

        // inspect_only cannot create, uninitialized catalog refuses read-only open, and existing catalog blocks recovery.
        let mut ro_cfg = Config::default_for(root.join("ro-cat"), root.join("ro-vol"));
        ro_cfg.inspect_only = true;
        assert_eq!(open_catalog(&ro_cfg, true).err().unwrap().code, "read_only");
        ro_cfg.inspect_only = false;
        assert_eq!(
            open_catalog(&ro_cfg, false).err().unwrap().code,
            "vault_not_initialized"
        );
        initialize(&ro_cfg).unwrap();
        assert_eq!(
            open_recovered_catalog(&ro_cfg, None).err().unwrap().code,
            "catalog_exists"
        );

        // only_entries accepts missing path and refuses unexpected filenames.
        assert!(only_entries(&root.join("no-dir-yet"), &["x"]).is_ok());
        let occupied = root.join("occupied");
        fs::create_dir_all(&occupied).unwrap();
        fs::write(occupied.join("stray.txt"), b"x").unwrap();
        assert_eq!(
            only_entries(&occupied, &[MARKER]).unwrap_err().code,
            "directory_not_empty"
        );

        // VolumeStatus::require_identity verifies schema_version, vault_id, volume_id, and label.
        let vol_dir = root.join("ident-vol");
        fs::create_dir_all(&vol_dir).unwrap();
        let vs = VolumeStatus {
            label: "primary".into(),
            volume_id: "vol-1".into(),
            path: vol_dir.clone(),
            state: "mounted",
            available_bytes: Some(1024),
            filesystem: "local".into(),
            filesystem_role: FilesystemRole::Baseline,
            read_only: false,
        };
        assert_eq!(
            vs.require_identity("vault-1").unwrap_err().code,
            "volume_unavailable"
        );
        let write_id = |schema_version: u32, vault_id: &str, volume_id: &str, label: &str| {
            fs::write(
                vol_dir.join(MARKER),
                serde_json::to_vec(&Identity {
                    schema_version,
                    vault_id: vault_id.into(),
                    volume_id: volume_id.into(),
                    label: label.into(),
                })
                .unwrap(),
            )
            .unwrap();
        };
        for (sv, va, vo, la) in [
            (2, "vault-1", "vol-1", "primary"),
            (1, "wrong-v", "vol-1", "primary"),
            (1, "vault-1", "wrong-vol", "primary"),
            (1, "vault-1", "vol-1", "wrong-label"),
        ] {
            write_id(sv, va, vo, la);
            assert_eq!(
                vs.require_identity("vault-1").unwrap_err().code,
                "volume_unavailable"
            );
        }
        write_id(1, "vault-1", "vol-1", "primary");
        vs.require_identity("vault-1").unwrap();
    }
}
