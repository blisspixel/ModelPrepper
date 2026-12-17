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
    #[serde(skip)]
    primary_identity: (u64, [u8; 16]),
    #[serde(skip)]
    root_existed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_root: Option<PathBuf>,
    #[serde(skip)]
    backup_identity: Option<(u64, [u8; 16])>,
    #[serde(skip)]
    pub shared_filesystem: bool,
    pub staging: PathBuf,
    pub available_bytes: u64,
    pub reserve_bytes: u64,
    pub suggested_budget_bytes: u64,
    pub budget_bytes: u64,
    /// Arithmetic margin at preview time, not a reservation or a workspace estimate.
    pub spare_after_limit_bytes: u64,
    pub weekly_limit_bytes: u64,
    pub network_route: &'static str,
    pub vault_id: Option<String>,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

impl Setup {
    /// Revalidate folders and limits immediately before saving a desktop preview.
    pub fn create_confirmed(&self, output: &Path) -> Result<Self> {
        let root = self.models.parent().ok_or_else(setup_changed)?;
        setup_bound(
            output,
            Some(root),
            self.backup_root.as_deref(),
            Some(&self.budget_bytes.to_string()),
            Some(&self.reserve_bytes.to_string()),
            true,
            Some(self),
        )
    }

    pub fn same_backup(&self, other: &Self) -> bool {
        self.backup_root == other.backup_root
            && self.backup_identity == other.backup_identity
            && self.shared_filesystem == other.shared_filesystem
    }
}

fn setup_changed() -> Error {
    Error::new(
        "setup_changed",
        "Storage or configuration changed. Reconnect the original disk and preview the vault again.",
    )
}

// Keep the observed identity only in the first-run preview, never in exports.
pub(super) fn folder_identity(path: &Path) -> Result<(u64, [u8; 16])> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(path).map_err(io)?;
        Ok((meta.dev(), u128::from(meta.ino()).to_le_bytes()))
    }
    #[cfg(windows)]
    {
        volume_kind::directory_id(path).map_err(io)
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

fn capacity(
    available: u64,
    reserve: u64,
    default_limit: u64,
    budget: Option<&str>,
) -> Result<(u64, u64, u64)> {
    let usable = available.saturating_sub(reserve);
    let suggested = default_limit.min(usable / 2);
    let unit = if suggested >= 1_000_000_000 {
        1_000_000_000
    } else if suggested >= 1_000_000 {
        1_000_000
    } else {
        1
    };
    let suggested = suggested / unit * unit;
    let chosen = budget
        .map(|value| crate::settings::parse_size(value, false))
        .transpose()?
        .unwrap_or(suggested);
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
    Ok((suggested, chosen, usable - chosen))
}

fn setup_reserve(requested: Option<&str>, available: u64, default: u64) -> Result<u64> {
    match requested {
        Some(value) => crate::settings::parse_size(value, false),
        None => Ok(default.min(available / 10)),
    }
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
    setup_bound(output, root, backup_root, budget, reserve, create, None)
}

fn setup_bound(
    output: &Path,
    root: Option<&Path>,
    backup_root: Option<&Path>,
    budget: Option<&str>,
    reserve: Option<&str>,
    create: bool,
    expected: Option<&Setup>,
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
    let root_existed = root.try_exists().map_err(io)?;
    let probe = if root_existed {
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
    let primary_identity = folder_identity(probe)?;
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
    let reserve = setup_reserve(reserve, available, config.storage.min_free_bytes)?;
    let (suggested, chosen, spare) =
        capacity(available, reserve, config.storage.max_stored_bytes, budget)?;
    config.storage.max_stored_bytes = chosen;
    config.storage.min_free_bytes = reserve;
    config.validate()?;
    if let Some(plan) = expected
        && (plan.vault_id.is_some()
            || plan.config != output
            || plan.models != config.volumes[0].path
            || plan.catalog != config.catalog_path
            || plan.staging != config.stage_dir()
            || plan.primary_identity != primary_identity
            || plan.root_existed != root_existed
            || plan.backup_identity != backup_identity
            || plan.backup_root != backup_root
            || plan.shared_filesystem != shared_filesystem
            || plan.weekly_limit_bytes != config.transfer.max_transfer_bytes_per_period
            || plan.network_route != crate::network::label(config.proxy()))
    {
        return Err(setup_changed());
    }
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
        primary_identity,
        root_existed,
        spare_after_limit_bytes: spare,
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
    #[test]
    fn budgets_use_current_free_bytes_and_leave_a_separate_margin() {
        let gb = 1_000_000_000;
        let limit = 500 * gb;
        // A shared 500 GB laptop with only 80 GB still free.
        assert_eq!(
            capacity(80 * gb, 20 * gb, limit, Some("15GB")).unwrap(),
            (30 * gb, 15 * gb, 45 * gb)
        );
        assert!(capacity(80 * gb, 20 * gb, limit, Some("61GB")).is_err());
        assert!(capacity(4 * gb, 5 * gb, limit, None).is_err());
        assert_eq!(
            capacity(60 * gb, 20 * gb, limit, Some("40GB")).unwrap().2,
            0
        );
        // An explicit 100 PB budget does not overflow or raise the default suggestion.
        let pb = 1_000_000 * gb;
        assert_eq!(
            capacity(110 * pb, 20 * gb, limit, Some("100PB")).unwrap(),
            (limit, 100 * pb, 10 * pb - 20 * gb)
        );
    }

    #[test]
    fn preview_rejects_replaced_primary_and_replaced_parent_before_creating_config() {
        for exists in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let volume = root.join("removable");
            fs::create_dir(&volume).unwrap();
            let vault = if exists {
                volume.clone()
            } else {
                volume.join("new")
            };
            let output = root.join("config.toml");
            let plan = setup(&output, Some(&vault), Some("1MB"), Some("1MB"), false).unwrap();
            let detached = root.join("detached");
            fs::rename(&volume, &detached).unwrap();
            fs::create_dir(&volume).unwrap();
            assert_eq!(
                plan.create_confirmed(&output).err().unwrap().code,
                "setup_changed"
            );
            assert!(!output.exists() && fs::read_dir(&volume).unwrap().next().is_none());
            fs::remove_dir(&volume).unwrap();
            fs::rename(detached, &volume).unwrap();
            assert!(plan.create_confirmed(&output).unwrap().vault_id.is_some());
        }
    }

    use super::*;

    #[test]
    fn only_an_omitted_setup_reserve_scales_with_free_space() {
        let default = Config::default_for("catalog".into(), "models".into())
            .storage
            .min_free_bytes;
        let reserve = |requested, available| setup_reserve(requested, available, default).unwrap();
        assert_eq!(reserve(None, 0), 0);
        assert_eq!(reserve(None, 12_000_000_009), 1_200_000_000);
        assert_eq!(reserve(None, 200_000_000_000), 20_000_000_000);
        assert_eq!(reserve(None, u64::MAX), 20_000_000_000);
        assert_eq!(reserve(Some("0"), 12_000_000_000), 0);
        assert_eq!(reserve(Some("4GB"), 12_000_000_000), 4_000_000_000);
        assert_eq!(reserve(Some("50GB"), 900_000_000_000), 50_000_000_000);
        assert!(setup_reserve(Some("unlimited"), 12_000_000_000, default).is_err());
    }

    #[test]
    fn setup_saves_the_computed_reserve_as_a_fixed_limit() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        let output = parent.join("config.toml");
        let root = parent.join("vault");
        for create in [false, true] {
            let plan = setup(&output, Some(&root), Some("1MB"), None, create).unwrap();
            let expected = 20_000_000_000.min(plan.available_bytes / 10);
            assert_eq!(plan.reserve_bytes, expected);
            assert_eq!(output.exists(), create);
            if create {
                let saved = Config::parse(&fs::read_to_string(&output).unwrap()).unwrap();
                assert_eq!(saved.storage.min_free_bytes, expected);
            }
        }
    }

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
