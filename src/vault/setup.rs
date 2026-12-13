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
