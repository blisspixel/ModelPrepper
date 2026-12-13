//! Offline first run. Creating an empty vault never authorizes a transfer.
use super::{Config, Error, Purpose, Result, check_path, filesystem, fs, io, only_entries};
use serde::Serialize;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct Setup {
    pub schema_version: u32,
    pub status: &'static str,
    pub config: PathBuf,
    pub catalog: PathBuf,
    pub models: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_root: Option<PathBuf>,
    #[serde(skip)]
    backup_identity: Option<(u64, u64)>,
    #[serde(skip)]
    pub shared_filesystem: bool,
    pub staging: PathBuf,
    pub available_bytes: u64,
    pub reserve_bytes: u64,
    pub suggested_budget_bytes: u64,
    pub budget_bytes: u64,
    pub weekly_limit_bytes: u64,
    pub network_route: &'static str,
    pub vault_id: Option<String>,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

impl Setup {
    pub fn same_backup(&self, other: &Self) -> bool {
        self.backup_root == other.backup_root
            && self.backup_identity == other.backup_identity
            && self.shared_filesystem == other.shared_filesystem
    }
}

// Keep the observed identity only in the first-run preview, never in exports.
fn folder_identity(path: &Path) -> Result<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(path).map_err(io)?;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let serial = volume_kind::probe(path).map_err(io)?.serial;
        Ok((
            u64::from(serial),
            fs::metadata(path).map_err(io)?.creation_time(),
        ))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(Error::new(
            "unsupported_platform",
            "Cannot identify the backup folder.",
        ))
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty()
        || path.to_str().is_none()
        || path
            .to_string_lossy()
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
    {
        return Err(Error::new(
            "unsafe_vault_path",
            "choose a UTF-8 path without dot segments",
        ));
    }
    let path = std::env::current_dir().map_err(io)?.join(path);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(Error::new(
            "unsafe_vault_path",
            "choose a folder below the disk root",
        ));
    }
    check_path(&path)?;
    Ok(path)
}

fn store(path: &Path, config: &Config) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::new("invalid_config", "config needs a parent directory"))?;
    let text =
        toml::to_string_pretty(config).map_err(|e| Error::new("invalid_config", e.to_string()))?;
    fs::create_dir_all(parent).map_err(io)?;
    check_path(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
    temp.write_all(text.as_bytes()).map_err(io)?;
    temp.as_file().sync_all().map_err(io)?;
    temp.persist_noclobber(path).map_err(|e| io(e.error))?;
    super::sync_directory(parent)
}

pub fn setup(
    output: &Path,
    root: Option<&Path>,
    budget: Option<&str>,
    reserve: Option<&str>,
    create: bool,
) -> Result<Setup> {
    setup_with_backup(output, root, None, budget, reserve, create)
}

/// Register an optional existing empty backup folder during first-run setup.
pub fn setup_with_backup(
    output: &Path,
    root: Option<&Path>,
    backup_root: Option<&Path>,
    budget: Option<&str>,
    reserve: Option<&str>,
    create: bool,
) -> Result<Setup> {
    let output = absolute(output)?;
    if output.try_exists().map_err(io)? {
        return Err(Error::new(
            "config_exists",
            "config already exists. Use status or init with that config, or choose another --config",
        ));
    }
    let root = match root {
        Some(path) => absolute(path)?,
        None => {
            let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .ok_or_else(|| Error::new("missing_home", "choose a vault folder with --root"))?;
            absolute(&home.join("ModelPrepper"))?
        }
    };
    if crate::config::paths_overlap(&root, &output) {
        return Err(Error::new(
            "overlapping_vault_paths",
            "choose a --config file outside the new vault folder",
        ));
    }
    if root.try_exists().map_err(io)? && !root.is_dir() {
        return Err(Error::new(
            "invalid_setup_root",
            "--root must name a directory, not an existing file",
        ));
    }
    let mut config = Config::default_for(root.join("catalog"), root.join("models"));
    let backup_root = backup_root.map(absolute).transpose()?;
    if let Some(path) = &backup_root {
        if crate::config::paths_overlap(&root, path) || crate::config::paths_overlap(&output, path)
        {
            return Err(Error::new(
                "overlapping_vault_paths",
                "Choose a separate backup folder outside the vault and configuration file.",
            ));
        }
        if !path.is_dir() {
            return Err(Error::new(
                "backup_unavailable",
                "Connect the backup disk and choose an existing empty folder.",
            ));
        }
        only_entries(path, &[])?;
        filesystem::admit(path, Purpose::Payload)?;
        config.volumes.push(crate::config::Volume {
            label: "backup".into(),
            path: path.clone(),
        });
    }
    super::validate_locations(&config)?;
    only_entries(&root, &[])?;
    let probe = if root.try_exists().map_err(io)? {
        &root
    } else {
        root.parent()
            .ok_or_else(|| Error::new("missing_parent", "choose an existing parent folder"))?
    };
    if !probe.is_dir() {
        return Err(Error::new(
            "missing_parent",
            "choose a vault folder directly under an existing directory",
        ));
    }
    filesystem::admit(probe, Purpose::Catalog)?;
    let backup_identity = backup_root.as_deref().map(folder_identity).transpose()?;
    let shared_filesystem = match &backup_root {
        Some(path) => filesystem::same_filesystem(path, probe)?,
        None => false,
    };
    let available = fs4::available_space(probe).map_err(io)?;
    if create && budget.is_none() {
        return Err(Error::new(
            "budget_required",
            "confirm the storage limit with --budget before using --yes",
        ));
    }
    let parse = |value: &str| crate::settings::parse_size(value, false);
    let reserve = reserve
        .map(parse)
        .transpose()?
        .unwrap_or(config.storage.min_free_bytes);
    let usable = available.saturating_sub(reserve);
    let suggested = config.storage.max_stored_bytes.min(usable / 2);
    let unit = if suggested >= 1_000_000_000 {
        1_000_000_000
    } else if suggested >= 1_000_000 {
        1_000_000
    } else {
        1
    };
    let suggested = suggested / unit * unit;
    let chosen = budget.map(parse).transpose()?.unwrap_or(suggested);
    if chosen == 0 || chosen > usable {
        return Err(Error::new(
            "insufficient_space",
            format!(
                "{} free, {} reserved. Choose a smaller --budget, another disk or adjust --reserve",
                crate::present::human_pair(available),
                crate::present::human_pair(reserve)
            ),
        ));
    }
    config.storage.max_stored_bytes = chosen;
    config.storage.min_free_bytes = reserve;
    config.validate()?;
    let vault_id = if create {
        store(&output, &config)?;
        Some(
            super::initialize(&config)
                .map_err(|e| {
                    Error::new(
                        e.code,
                        format!("{}. Config saved. Retry init with that config", e.message),
                    )
                })?
                .vault_id,
        )
    } else {
        None
    };
    Ok(Setup {
        schema_version: 1,
        status: if create {
            "vault_created"
        } else {
            "setup_preview"
        },
        config: output,
        catalog: config.catalog_path.clone(),
        models: config.volumes[0].path.clone(),
        backup_root,
        backup_identity,
        shared_filesystem,
        staging: config.stage_dir(),
        available_bytes: available,
        reserve_bytes: reserve,
        suggested_budget_bytes: suggested,
        budget_bytes: chosen,
        weekly_limit_bytes: config.transfer.max_transfer_bytes_per_period,
        network_route: crate::network::label(config.proxy()),
        vault_id,
        transfer_authorized: false,
        workspace_bytes: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_folder_is_explicit_empty_and_rechecked_on_create() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let output = root.join("config.toml");
        let primary = root.join("vault");
        let backup = root.join("other");
        let run = |folder: &Path, create| {
            setup_with_backup(
                &output,
                Some(&primary),
                Some(folder),
                Some("1MB"),
                Some("1MB"),
                create,
            )
        };
        assert!(run(&primary, false).is_err());
        assert!(run(&backup, false).is_err());
        fs::create_dir(&backup).unwrap();
        let preview = run(&backup, false).unwrap();
        assert_eq!(preview.backup_root.as_ref(), Some(&backup));
        assert!(!output.exists() && !primary.exists());
        let unrelated = backup.join("keep");
        fs::write(&unrelated, b"safe").unwrap();
        assert!(run(&backup, true).is_err());
        assert!(!output.exists() && !primary.exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"safe");
        fs::remove_file(unrelated).unwrap();
        run(&backup, true).unwrap();
        let config = Config::parse(&fs::read_to_string(&output).unwrap()).unwrap();
        let status = crate::vault::status(&config).unwrap();
        assert_eq!(status.volumes.len(), 2);
        assert!(status.volumes.iter().all(|v| v.state == "mounted"));
    }
}
