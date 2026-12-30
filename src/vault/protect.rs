//! Explicit owner protection for exact preserved revisions.
//! Protection is recorded in catalog schema 11 and mirrored as a small
//! recovery sidecar inside mounted writable bundle directories so pins survive
//! both catalog snapshots and offline bundle rebuilds without altering
//! `modelprepper-bundle.json`.
use super::{
    Catalog, check_path, db, identities, io, is_link_or_reparse, open_catalog, restore, upstream,
    volume_status,
};
use crate::{Config, Error, Result, validation::validate_hex};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};

pub const SIDECAR_NAME: &str = ".modelprepper-protected.json";
const SIDECAR_CAP: u64 = 4096;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Sidecar {
    pub schema_version: u32,
    pub plan_id: String,
    pub reason: String,
    pub protected_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProtectedPlan {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub volume_label: String,
    pub reason: String,
    pub protected_at_utc: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProtectChange {
    pub schema_version: u32,
    pub action: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub reason: String,
    pub sidecar_synced: bool,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProtectedReport {
    pub schema_version: u32,
    pub protected: Vec<ProtectedPlan>,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

fn validate_reason(reason: Option<&str>) -> Result<String> {
    let trimmed = reason.unwrap_or("").trim();
    if trimmed.len() > 200 || trimmed.chars().any(char::is_control) {
        return Err(Error::new(
            "invalid_protection_reason",
            "A protection reason must be at most 200 characters with no control characters.",
        ));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn read_sidecar(bundle_dir: &Path, expected_plan_id: &str) -> Result<Option<Sidecar>> {
    let path = bundle_dir.join(SIDECAR_NAME);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(error)),
    };
    if !meta.is_file() || is_link_or_reparse(&meta) || meta.len() > SIDECAR_CAP {
        return Ok(None);
    }
    let mut text = String::new();
    fs::File::open(&path)
        .map_err(io)?
        .take(SIDECAR_CAP + 1)
        .read_to_string(&mut text)
        .map_err(io)?;
    if text.len() as u64 > SIDECAR_CAP {
        return Ok(None);
    }
    let Ok(mut sidecar) = serde_json::from_str::<Sidecar>(&text) else {
        return Ok(None);
    };
    let Ok(clean_reason) = validate_reason(Some(&sidecar.reason)) else {
        return Ok(None);
    };
    if sidecar.schema_version != 1
        || sidecar.plan_id != expected_plan_id
        || sidecar.protected_at < 0
    {
        return Ok(None);
    }
    sidecar.reason = clean_reason;
    Ok(Some(sidecar))
}

pub(super) fn write_sidecar(bundle_dir: &Path, sidecar: &Sidecar) -> Result<()> {
    write_sidecar_from(bundle_dir, sidecar, bundle_dir)
}

/// Use a scratch location on the same volume when an interrupted write
/// must leave no temporary file inside the directory being published.
pub(super) fn write_sidecar_from(
    bundle_dir: &Path,
    sidecar: &Sidecar,
    scratch: &Path,
) -> Result<()> {
    check_path(bundle_dir)?;
    check_path(scratch)?;
    let target = bundle_dir.join(SIDECAR_NAME);
    if let Ok(meta) = fs::symlink_metadata(&target)
        && is_link_or_reparse(&meta)
    {
        return Err(Error::new(
            "unsafe_vault_path",
            "protection sidecar cannot be a symlink or reparse point",
        ));
    }
    let body = serde_json::to_vec(sidecar)
        .map_err(|error| Error::new("output_failed", error.to_string()))?;
    let temp = scratch.join(format!(
        ".modelprepper-protected.tmp-{}",
        uuid::Uuid::new_v4()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(io)?;
    if let Err(error) = file.write_all(&body).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(io(error));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        return Err(io(error));
    }
    super::adoption::sync_dir(bundle_dir)?;
    if scratch != bundle_dir {
        super::adoption::sync_dir(scratch)?;
    }
    Ok(())
}

fn remove_sidecar(bundle_dir: &Path) -> Result<()> {
    check_path(bundle_dir)?;
    let target = bundle_dir.join(SIDECAR_NAME);
    let meta = match fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io(error)),
    };
    if is_link_or_reparse(&meta) || !meta.is_file() {
        return Err(Error::new(
            "unsafe_vault_path",
            "protection sidecar cannot be a symlink or reparse point",
        ));
    }
    fs::remove_file(&target).map_err(io)?;
    super::adoption::sync_dir(bundle_dir)
}

pub(super) fn restore_record(tx: &Transaction<'_>, sidecar: &Sidecar) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO protected_plans (plan_id, reason, protected_at)
         VALUES (?1, ?2, ?3)",
        params![sidecar.plan_id, sidecar.reason, sidecar.protected_at],
    )
    .map_err(db)?;
    Ok(())
}

pub(super) fn load_sidecar_for(db_conn: &Connection, plan_id: &str) -> Result<Option<Sidecar>> {
    db_conn
        .query_row(
            "SELECT reason, protected_at FROM protected_plans WHERE plan_id=?1",
            params![plan_id],
            |row| {
                Ok(Sidecar {
                    schema_version: 1,
                    plan_id: plan_id.to_owned(),
                    reason: row.get(0)?,
                    protected_at: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(db)
}

pub(super) fn any_protected(db_conn: &Connection, plan_ids: &[String]) -> Result<bool> {
    for plan_id in plan_ids {
        let found: bool = db_conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM protected_plans WHERE plan_id=?1)",
                params![plan_id],
                |row| row.get(0),
            )
            .map_err(db)?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn list_locked(catalog: &Catalog) -> Result<Vec<ProtectedPlan>> {
    let mut stmt = catalog
        .db
        .prepare(
            "SELECT p.plan_id, c.repo_id, c.resolved_revision, c.provenance, c.volume_label, p.reason, p.protected_at
             FROM protected_plans p
             JOIN custody c ON c.plan_id = p.plan_id
             ORDER BY p.plan_id",
        )
        .map_err(db)?;
    let rows = stmt
        .query_map([], |row| {
            let protected_at: i64 = row.get(6)?;
            Ok(ProtectedPlan {
                plan_id: row.get(0)?,
                repo_id: row.get(1)?,
                resolved_revision: row.get(2)?,
                provenance: row.get(3)?,
                volume_label: row.get(4)?,
                reason: row.get(5)?,
                protected_at_utc: upstream::utc(protected_at),
            })
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    for row in &rows {
        validate_hex(&row.plan_id, 64)?;
    }
    Ok(rows)
}

fn ensure_sidecar_unreserved(row: &restore::CustodyRow) -> Result<()> {
    let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&row.manifest) else {
        return Ok(());
    };
    if entries.iter().any(|entry| {
        entry
            .get("path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| path.eq_ignore_ascii_case(SIDECAR_NAME))
    }) {
        return Err(Error::new(
            "unsafe_vault_path",
            "protection sidecar path is already used by a manifest entry",
        ));
    }
    Ok(())
}

fn sync_sidecars(
    catalog: &Catalog,
    config: &Config,
    row: &restore::CustodyRow,
    sidecar: Option<&Sidecar>,
) -> Result<bool> {
    ensure_sidecar_unreserved(row)?;
    let owner = identities(catalog, config)?;
    let mut locations: Vec<(String, String)> =
        vec![(row.volume_label.clone(), row.relative.clone())];
    let mut stmt = catalog
        .db
        .prepare("SELECT volume_label, relative_dir FROM replicas WHERE plan_id=?1")
        .map_err(db)?;
    let replicas = stmt
        .query_map(params![&row.plan_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    locations.extend(replicas);

    let mut all_synced = !locations.is_empty();
    for (label, rel) in locations {
        if !super::adoption::valid_relative_dir(&row.repo, &row.revision, &rel)
            || !restore::safe_relative(&rel)
        {
            return Err(Error::new(
                "unsafe_vault_path",
                "recorded bundle path is outside the preserved revision layout",
            ));
        }
        let Some((identity, path)) = owner
            .volumes
            .iter()
            .find(|(id, _)| id.label == label)
            .cloned()
        else {
            all_synced = false;
            continue;
        };
        let vol = volume_status(identity, path)?;
        if vol.state != "mounted" || vol.read_only {
            all_synced = false;
            continue;
        }
        vol.require_identity(&owner.vault_id)?;
        let dir = fs::canonicalize(&vol.path).map_err(io)?.join(&rel);
        if !dir.is_dir() {
            all_synced = false;
            continue;
        }
        match sidecar {
            Some(record) => write_sidecar(&dir, record)?,
            None => remove_sidecar(&dir)?,
        }
    }
    Ok(all_synced)
}

/// Explicitly protect one preserved revision in custody.
pub fn protect_plan(config: &Config, plan_id: &str, reason: Option<&str>) -> Result<ProtectChange> {
    validate_hex(plan_id, 64)?;
    let requested_reason = reason.map(|r| validate_reason(Some(r))).transpose()?;
    let catalog = open_catalog(config, false)?;
    let row = restore::load_custody(&catalog, plan_id)?
        .ok_or_else(|| Error::new("plan_not_stored", "That plan is not in custody."))?;

    let tx = catalog.db.unchecked_transaction().map_err(db)?;
    match requested_reason {
        Some(text) => {
            tx.execute(
                "INSERT INTO protected_plans (plan_id, reason)
                 VALUES (?1, ?2)
                 ON CONFLICT(plan_id) DO UPDATE SET reason = excluded.reason",
                params![plan_id, text],
            )
            .map_err(db)?;
        }
        None => {
            tx.execute(
                "INSERT INTO protected_plans (plan_id, reason)
                 VALUES (?1, '')
                 ON CONFLICT(plan_id) DO NOTHING",
                params![plan_id],
            )
            .map_err(db)?;
        }
    }
    let sidecar = load_sidecar_for(&tx, plan_id)?
        .ok_or_else(|| Error::new("invalid_catalog", "protected plan row missing"))?;
    ensure_sidecar_unreserved(&row)?;
    tx.commit().map_err(db)?;
    let sidecar_synced = sync_sidecars(&catalog, config, &row, Some(&sidecar))?;
    Ok(ProtectChange {
        schema_version: 1,
        action: "protected",
        plan_id: row.plan_id,
        repo_id: row.repo,
        resolved_revision: row.revision,
        reason: sidecar.reason,
        sidecar_synced,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Remove an explicit protection pin without deleting custody or files.
pub fn unprotect_plan(config: &Config, plan_id: &str) -> Result<ProtectChange> {
    validate_hex(plan_id, 64)?;
    let catalog = open_catalog(config, false)?;
    let row = restore::load_custody(&catalog, plan_id)?
        .ok_or_else(|| Error::new("plan_not_stored", "That plan is not in custody."))?;
    let Some(existing) = load_sidecar_for(&catalog.db, plan_id)? else {
        return Err(Error::new(
            "plan_not_protected",
            "That plan is not explicitly protected.",
        ));
    };
    ensure_sidecar_unreserved(&row)?;
    let tx = catalog.db.unchecked_transaction().map_err(db)?;
    tx.execute(
        "DELETE FROM protected_plans WHERE plan_id=?1",
        params![plan_id],
    )
    .map_err(db)?;
    tx.commit().map_err(db)?;
    let sidecar_synced = sync_sidecars(&catalog, config, &row, None)?;
    Ok(ProtectChange {
        schema_version: 1,
        action: "unprotected",
        plan_id: row.plan_id,
        repo_id: row.repo,
        resolved_revision: row.revision,
        reason: existing.reason,
        sidecar_synced,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// List all explicitly protected revisions in this vault offline.
pub fn protected_plans(config: &Config) -> Result<ProtectedReport> {
    let catalog = open_catalog(config, false)?;
    Ok(ProtectedReport {
        schema_version: 1,
        protected: list_locked(&catalog)?,
        network_contact: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{import_baseline, initialize, locate, rebuild, replica, status};
    use std::fs;
    use tempfile::TempDir;

    fn vault_with_two_volumes() -> (TempDir, Config, String, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let config_path = root.join("config.toml");
        let mut config = Config::default_for("catalog".into(), "primary".into());
        config.storage.min_free_bytes = 1_000_000;
        config.volumes.push(crate::config::Volume {
            label: "backup".into(),
            path: "backup".into(),
        });
        fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
        let config = locate(&config, &config_path).unwrap();
        initialize(&config).unwrap();

        let src = root.join("model-src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("model.gguf"), b"model-bytes").unwrap();
        let imported = import_baseline(
            &config,
            &src,
            "example/protected-model",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        (dir, config, imported.plan_id, root)
    }

    #[test]
    fn protect_survives_replica_and_offline_rebuild_and_unprotect_cleans_sidecar() {
        let (_dir, config, plan_id, _root) = vault_with_two_volumes();

        let protected = protect_plan(&config, &plan_id, Some("Keep forever")).unwrap();
        assert_eq!(protected.action, "protected");
        assert_eq!(protected.reason, "Keep forever");
        assert!(protected.sidecar_synced);
        assert!(!protected.network_contact);
        assert!(!protected.transfer_authorized);

        // Re-protecting without --reason preserves the existing reason.
        let preserved = protect_plan(&config, &plan_id, None).unwrap();
        assert_eq!(preserved.reason, "Keep forever");
        assert!(
            crate::present::render_protect_change(&preserved)
                .contains("Revision explicitly protected")
        );

        // Updating with an explicit --reason replaces it.
        let updated = protect_plan(&config, &plan_id, Some("Updated pin")).unwrap();
        assert_eq!(updated.reason, "Updated pin");

        // Visible in status, protected_plans, and rendered text.
        let st = status(&config).unwrap();
        assert_eq!(st.protected.len(), 1);
        assert_eq!(st.protected[0].plan_id, plan_id);
        let listed = protected_plans(&config).unwrap();
        assert_eq!(listed.protected.len(), 1);
        assert!(crate::present::render_protected(&listed).contains("Updated pin"));

        // Replicating copies the protection sidecar to the backup volume.
        replica(&config, &plan_id, "backup").unwrap();

        // Delete the catalog completely and rebuild offline: protection pin survives!
        fs::remove_file(config.catalog_path.join("catalog.sqlite3")).unwrap();
        let _ = fs::remove_file(config.catalog_path.join("catalog.sqlite3-wal"));
        let _ = fs::remove_file(config.catalog_path.join("catalog.sqlite3-shm"));
        rebuild(&config).unwrap();

        let after_rebuild = protected_plans(&config).unwrap();
        assert_eq!(after_rebuild.protected.len(), 1);
        assert_eq!(after_rebuild.protected[0].plan_id, plan_id);
        assert_eq!(after_rebuild.protected[0].reason, "Updated pin");

        // Unprotecting removes the catalog row and sidecars without deleting custody.
        let unprotected = unprotect_plan(&config, &plan_id).unwrap();
        assert_eq!(unprotected.action, "unprotected");
        assert!(unprotected.sidecar_synced);
        assert!(
            crate::present::render_protect_change(&unprotected)
                .contains("Explicit protection removed")
        );
        let empty = protected_plans(&config).unwrap();
        assert!(empty.protected.is_empty());
        assert!(crate::present::render_protected(&empty).contains("No explicitly protected"));
        assert_eq!(status(&config).unwrap().preserved.len(), 1);
        assert_eq!(
            unprotect_plan(&config, &plan_id).unwrap_err().code,
            "plan_not_protected"
        );
    }

    #[test]
    fn protect_handles_offline_volume_and_invalid_sidecars() {
        let (_dir, config, plan_id, root) = vault_with_two_volumes();
        let bundle_dir = config.volumes[0]
            .path
            .join("preserved/example/protected-model/0123456789abcdef0123456789abcdef01234567");

        // Malformed, wrong-plan, and whitespace-padded sidecars are handled safely.
        let sidecar_path = bundle_dir.join(SIDECAR_NAME);
        fs::write(&sidecar_path, b"not-json").unwrap();
        assert!(read_sidecar(&bundle_dir, &plan_id).unwrap().is_none());

        let wrong_plan = Sidecar {
            schema_version: 1,
            plan_id: "c".repeat(64),
            reason: "wrong".into(),
            protected_at: 100,
        };
        fs::write(&sidecar_path, serde_json::to_vec(&wrong_plan).unwrap()).unwrap();
        assert!(read_sidecar(&bundle_dir, &plan_id).unwrap().is_none());

        let padded = Sidecar {
            schema_version: 1,
            plan_id: plan_id.clone(),
            reason: "  trimmed  ".into(),
            protected_at: 100,
        };
        fs::write(&sidecar_path, serde_json::to_vec(&padded).unwrap()).unwrap();
        assert_eq!(
            read_sidecar(&bundle_dir, &plan_id).unwrap().unwrap().reason,
            "trimmed"
        );
        fs::remove_file(&sidecar_path).unwrap();

        // Oversized sidecar is ignored safely.
        fs::write(&sidecar_path, vec![b'a'; 4097]).unwrap();
        assert!(read_sidecar(&bundle_dir, &plan_id).unwrap().is_none());
        fs::remove_file(&sidecar_path).unwrap();

        // Protecting while the primary volume is offline records the catalog row
        // and reports sidecar_synced = false cleanly.
        let moved = root.join("primary-offline");
        fs::rename(&config.volumes[0].path, &moved).unwrap();
        let offline = protect_plan(&config, &plan_id, None).unwrap();
        assert!(!offline.sidecar_synced);
        assert!(offline.reason.is_empty());
        assert!(crate::present::render_protect_change(&offline).contains("catalog only"));
        assert!(
            crate::present::render_protected(&protected_plans(&config).unwrap())
                .contains("Explicitly protected")
        );
        fs::rename(&moved, &config.volumes[0].path).unwrap();

        // Collection custody reports "explicitly protected" for a pinned plan.
        let col_toml = "schema_version = 1\nname = \"pinned\"\n[[entries]]\nrepo_id = \"example/protected-model\"\nrevision = \"0123456789abcdef0123456789abcdef01234567\"\nnote = \"\"\n";
        crate::collection::store(&config, col_toml).unwrap();
        let custody = crate::collection::custody(&config, "pinned").unwrap();
        assert!(custody.entries[0].blocks.contains(&"explicitly protected"));

        // Unprotecting when no sidecar file exists on disk succeeds cleanly with sidecar_synced = true.
        let clean_unprotect = unprotect_plan(&config, &plan_id).unwrap();
        assert!(clean_unprotect.sidecar_synced);
    }

    #[test]
    fn protect_refuses_missing_plan_and_invalid_reason() {
        let (_dir, config, plan_id, _root) = vault_with_two_volumes();
        let missing = "b".repeat(64);
        assert_eq!(
            protect_plan(&config, &missing, None).unwrap_err().code,
            "plan_not_stored"
        );
        assert_eq!(
            unprotect_plan(&config, &missing).unwrap_err().code,
            "plan_not_stored"
        );
        assert_eq!(
            protect_plan(&config, &plan_id, Some("bad\nreason"))
                .unwrap_err()
                .code,
            "invalid_protection_reason"
        );
        let too_long = "x".repeat(201);
        assert_eq!(
            protect_plan(&config, &plan_id, Some(&too_long))
                .unwrap_err()
                .code,
            "invalid_protection_reason"
        );
    }
}
