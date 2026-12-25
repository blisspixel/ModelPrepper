//! Read-only runtime view exporter using `std::io::copy` (kernel `copy_file_range` /
//! CoW reflink friendly on Btrfs/XFS with independent inodes). Never mutates the
//! sealed custody bundle, never follows symlinks, and never executes a runtime.
use super::{
    adoption,
    backup::canonical_managed_path,
    check_path, db, identities, open_catalog, report,
    scrub::{validated_bundle_dir, verify_copy_dir_with_manifest},
    seal,
};
use crate::{Config, Error, Result, verify};
use rusqlite::OptionalExtension;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

pub const VIEW_MANIFEST: &str = "modelprepper-view.json";

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ViewExport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub output_dir: PathBuf,
    pub file_count: usize,
    pub logical_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocated_bytes: Option<u64>,
    pub offline_task: &'static str,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

#[derive(Serialize)]
struct ViewManifest<'a> {
    schema_version: u32,
    plan_id: &'a str,
    repo_id: &'a str,
    resolved_revision: &'a str,
    provenance: &'a str,
    offline_task: &'static str,
    files: Vec<&'a str>,
}

/// Export one verified custody bundle as a read-only directory suitable for
/// pointing local inference tools outside managed vault volumes.
pub fn export_view(config: &Config, plan_id: &str, output_dir: &Path) -> Result<ViewExport> {
    if !output_dir.is_absolute() {
        return Err(Error::new(
            "unsafe_path",
            "use an absolute path for --output",
        ));
    }
    if output_dir
        .components()
        .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    {
        return Err(Error::new(
            "unsafe_path",
            "view export path must not contain '.' or '..' components",
        ));
    }
    check_path(output_dir)?;
    if output_dir.exists() {
        return Err(Error::new(
            "output_exists",
            "view export destination already exists; choose a new directory",
        ));
    }
    let candidate = canonical_managed_path(output_dir)?;
    for managed in std::iter::once(&config.catalog_path)
        .chain(std::iter::once(&config.stage_dir()))
        .chain(config.volumes.iter().map(|v| &v.path))
    {
        if crate::config::paths_overlap(&candidate, &canonical_managed_path(managed)?) {
            return Err(Error::new(
                "overlapping_vault_paths",
                "view export destination must be outside the catalog, staging folder, and vault volumes",
            ));
        }
    }
    let output_parent = output_dir
        .parent()
        .ok_or_else(|| Error::new("unsafe_path", "choose a valid output directory"))?;
    check_path(output_parent)?;
    fs::create_dir_all(output_parent).map_err(super::io)?;
    check_path(output_parent)?;

    let catalog = open_catalog(config, false)?;
    let owner = identities(&catalog, config)?;
    let status = report(&catalog, config)?;
    let (volume_label, repo_id, revision, relative_dir, provenance, manifest): (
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
        .optional()
        .map_err(db)?
        .ok_or_else(|| Error::new("plan_not_found", "no custody record found for this plan"))?;

    let vol = status
        .volumes
        .iter()
        .find(|v| v.label == volume_label && v.state == "mounted")
        .ok_or_else(|| Error::new("volume_unavailable", "custody volume is not mounted"))?;
    vol.require_identity(&owner.vault_id)?;
    let source_dir = validated_bundle_dir(&vol.path, &repo_id, &revision, &relative_dir)?;
    verify_copy_dir_with_manifest(
        &source_dir,
        plan_id,
        &repo_id,
        &revision,
        "custody",
        &provenance,
        Some(&manifest),
        true,
    )?;
    let bundle = seal::read_published_bundle(&source_dir.join(seal::BUNDLE_NAME))?;
    if bundle
        .files
        .iter()
        .any(|f| f.path.eq_ignore_ascii_case(VIEW_MANIFEST))
    {
        return Err(Error::new(
            "destination_conflict",
            "bundle payload conflicts with modelprepper-view.json",
        ));
    }

    let stage_temp = tempfile::Builder::new()
        .prefix(".modelprepper-view-")
        .tempdir_in(output_parent)
        .map_err(super::io)?;
    let stage_root = stage_temp.path().to_path_buf();
    let mut logical_bytes = 0u64;
    let mut allocated_sum: Option<u64> = Some(0);
    let mut file_names = Vec::with_capacity(bundle.files.len());
    for file in &bundle.files {
        let meta = verify::metadata_nofollow(&source_dir, &file.path)?;
        if !matches!(meta, Some(m) if m.is_file()) {
            return Err(Error::new(
                "unsafe_vault_path",
                format!("{} is not a regular file", file.path),
            ));
        }
        let src = verify::local_path(&source_dir, &file.path);
        let dst = verify::local_path(&stage_root, &file.path);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(super::io)?;
        }
        let mut input = File::open(&src).map_err(super::io)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dst)
            .map_err(super::io)?;
        let copied = std::io::copy(&mut input, &mut output).map_err(super::io)?;
        if copied != file.size_bytes {
            return Err(Error::new(
                "size_mismatch",
                format!("{} changed during view export", file.path),
            ));
        }
        output.sync_all().map_err(super::io)?;
        let mut perms = output.metadata().map_err(super::io)?.permissions();
        perms.set_readonly(true);
        output.set_permissions(perms).map_err(super::io)?;
        drop(output);
        logical_bytes = logical_bytes.saturating_add(copied);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let (Some(acc), Ok(meta)) = (allocated_sum, fs::symlink_metadata(&dst)) {
                allocated_sum = acc.checked_add(meta.blocks().saturating_mul(512));
            } else {
                allocated_sum = None;
            }
        }
        #[cfg(not(unix))]
        {
            allocated_sum = None;
        }
        file_names.push(file.path.as_str());
    }

    let manifest = ViewManifest {
        schema_version: 1,
        plan_id,
        repo_id: &repo_id,
        resolved_revision: &revision,
        provenance: &provenance,
        offline_task: "untested",
        files: file_names,
    };
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| Error::new("output_failed", e.to_string()))?;
    manifest_bytes.push(b'\n');
    let mut mf = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(stage_root.join(VIEW_MANIFEST))
        .map_err(super::io)?;
    mf.write_all(&manifest_bytes).map_err(super::io)?;
    mf.sync_all().map_err(super::io)?;
    let mut mf_perms = mf.metadata().map_err(super::io)?.permissions();
    mf_perms.set_readonly(true);
    mf.set_permissions(mf_perms).map_err(super::io)?;
    drop(mf);
    adoption::sync_dir(&stage_root)?;
    if output_dir.exists() {
        return Err(Error::new(
            "output_exists",
            "view export destination already exists; choose a new directory",
        ));
    }
    fs::rename(&stage_root, output_dir).map_err(super::io)?;
    let _ = stage_temp.keep();
    adoption::sync_dir(output_parent)?;

    Ok(ViewExport {
        schema_version: 1,
        status: "exported",
        plan_id: plan_id.to_owned(),
        repo_id,
        resolved_revision: revision,
        output_dir: output_dir.to_path_buf(),
        file_count: bundle.files.len(),
        logical_bytes,
        allocated_bytes: allocated_sum,
        offline_task: "untested",
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_export_copies_readonly_and_enforces_path_guards() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let primary = root.join("primary");
        let mut config = Config::default_for(root.join("catalog"), primary);
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();

        let src = root.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("sub/model.gguf"), b"gguf-bytes").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/view-model",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        let view_dir = root.join("runtime-view");
        let exported = export_view(&config, &imported.plan_id, &view_dir).unwrap();
        assert_eq!(exported.status, "exported");
        assert_eq!(exported.file_count, 1);
        assert_eq!(exported.logical_bytes, 10);
        assert_eq!(exported.offline_task, "untested");
        assert!(!exported.vault_mutated);
        let projected = view_dir.join("sub/model.gguf");
        assert_eq!(fs::read(&projected).unwrap(), b"gguf-bytes");
        assert!(fs::metadata(&projected).unwrap().permissions().readonly());
        assert!(view_dir.join(VIEW_MANIFEST).is_file());
        assert!(crate::present::render_view_export(&exported, 80).contains("exported"));
        let no_alloc = ViewExport {
            allocated_bytes: None,
            ..exported
        };
        assert!(!crate::present::render_view_export(&no_alloc, 80).contains("allocated on disk"));

        // Existing, relative, overlapping, and missing plan guards.
        assert_eq!(
            export_view(&config, &imported.plan_id, &view_dir)
                .unwrap_err()
                .code,
            "output_exists"
        );
        assert_eq!(
            export_view(&config, &imported.plan_id, Path::new("rel-view"))
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert_eq!(
            export_view(&config, &imported.plan_id, &config.catalog_path.join("v"))
                .unwrap_err()
                .code,
            "overlapping_vault_paths"
        );
        assert_eq!(
            export_view(&config, &"0".repeat(64), &root.join("missing-view"))
                .unwrap_err()
                .code,
            "plan_not_found"
        );
        let dot_view = dir.path().join("a").join("..").join("b");
        assert!(
            dot_view
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        );
        assert_eq!(
            export_view(&config, &imported.plan_id, &dot_view)
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert_eq!(
            export_view(&config, &imported.plan_id, &config.stage_dir().join("view"))
                .unwrap_err()
                .code,
            "overlapping_vault_paths"
        );
    }
}
