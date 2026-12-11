use crate::{
    Error, Result,
    validation::{normalize_repo, validate_revision},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub catalog_path: PathBuf,
    pub licenses: Licenses,
    pub storage: Storage,
    pub transfer: Transfer,
    pub approval: Approval,
    pub files: FilePolicy,
    pub volumes: Vec<Volume>,
    #[serde(default)]
    pub watches: Vec<Watch>,
    /// How often the installed timer checks watches. Not part of the policy.
    #[serde(default)]
    pub schedule: ScheduleSettings,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSettings {
    /// hourly, 6h, daily or weekly.
    pub frequency: String,
}

impl Default for ScheduleSettings {
    fn default() -> Self {
        Self {
            frequency: "daily".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Licenses {
    pub allow: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Storage {
    pub default_volume: String,
    #[serde(with = "crate::settings::size")]
    pub max_stored_bytes: u64,
    #[serde(with = "crate::settings::size")]
    pub min_free_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Transfer {
    #[serde(with = "crate::settings::size_or_unlimited")]
    pub max_transfer_bytes_per_period: u64,
    pub period: String,
    pub max_parallel_files: u32,
    /// Where partial downloads wait. Defaults to `modelprepper-stage` beside the
    /// default models folder. Not part of the policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub mode: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FilePolicy {
    pub profile: String,
    pub include_repo_code: bool,
    pub include_gguf: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub source: String,
    pub repo_type: String,
    pub repo_id: String,
    pub revision: String,
    pub update_policy: String,
}

impl Config {
    pub fn default_for(catalog: PathBuf, volume: PathBuf) -> Self {
        Self {
            schema_version: 1,
            catalog_path: catalog,
            licenses: Licenses {
                allow: vec!["apache-2.0".into(), "mit".into()],
            },
            storage: Storage {
                default_volume: "primary".into(),
                max_stored_bytes: 500_000_000_000,
                min_free_bytes: 20_000_000_000,
            },
            transfer: Transfer {
                max_transfer_bytes_per_period: 5_000_000_000_000,
                period: "utc-week".into(),
                max_parallel_files: 2,
                stage_path: None,
            },
            approval: Approval {
                mode: "manual".into(),
            },
            files: FilePolicy {
                profile: "publisher-safetensors-v1".into(),
                include_repo_code: false,
                include_gguf: false,
            },
            volumes: vec![Volume {
                label: "primary".into(),
                path: volume,
            }],
            watches: vec![],
            schedule: ScheduleSettings::default(),
        }
    }

    /// The downloads (staging) folder: `transfer.stage_path`, or
    /// `modelprepper-stage` beside the default models folder. A models folder at a
    /// drive or filesystem root has no beside, so the folder goes beside the catalog.
    pub fn stage_dir(&self) -> PathBuf {
        if let Some(path) = &self.transfer.stage_path {
            return path.clone();
        }
        let volume = self
            .volumes
            .iter()
            .find(|volume| volume.label == self.storage.default_volume)
            .map(|volume| volume.path.as_path())
            .unwrap_or_else(|| Path::new(""));
        let beside = volume
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .or_else(|| self.catalog_path.parent())
            .unwrap_or_else(|| Path::new(""));
        beside.join(crate::settings::STAGE_DIR_NAME)
    }

    pub fn parse(input: &str) -> Result<Self> {
        let value: Self =
            toml::from_str(input).map_err(|e| Error::new("invalid_config", e.message()))?;
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(Error::new(
                "unsupported_schema",
                "config schema_version must be 1",
            ));
        }
        if self.catalog_path.as_os_str().is_empty() {
            return Err(Error::new("invalid_config", "catalog_path cannot be empty"));
        }
        if self.licenses.allow.is_empty()
            || self
                .licenses
                .allow
                .iter()
                .any(|id| !matches!(id.as_str(), "mit" | "apache-2.0"))
            || self.licenses.allow.iter().collect::<BTreeSet<_>>().len()
                != self.licenses.allow.len()
        {
            return Err(Error::new(
                "invalid_config",
                "allow unique license ids: mit, apache-2.0",
            ));
        }
        if self.storage.max_stored_bytes == 0
            || self.transfer.max_transfer_bytes_per_period == 0
            || !(1..=8).contains(&self.transfer.max_parallel_files)
        {
            return Err(Error::new(
                "invalid_config",
                "budgets must be positive and max_parallel_files must be 1..8",
            ));
        }
        crate::schedule::Frequency::parse(&self.schedule.frequency)
            .map_err(|error| Error::new("invalid_config", error.message))?;
        if self.transfer.period != "utc-week" || self.approval.mode != "manual" {
            return Err(Error::new(
                "unsupported_policy",
                "only utc-week periods and manual approval are implemented",
            ));
        }
        if self.files.include_repo_code || self.files.include_gguf {
            return Err(Error::new(
                "unsupported_policy",
                "include_repo_code and include_gguf stay rejected; name GGUF files under selected-gguf-v1",
            ));
        }
        if !matches!(
            self.files.profile.as_str(),
            "publisher-safetensors-v1" | "selected-gguf-v1"
        ) {
            return Err(Error::new(
                "unsupported_policy",
                "only publisher-safetensors-v1 and selected-gguf-v1 are implemented",
            ));
        }
        let mut labels = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for volume in &self.volumes {
            if volume.label.is_empty()
                || !volume
                    .label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                || volume.path.as_os_str().is_empty()
                || !labels.insert(&volume.label)
                || !paths.insert(&volume.path)
            {
                return Err(Error::new(
                    "invalid_config",
                    "volumes need unique labels and paths; labels use letters, digits, '-' or '_'",
                ));
            }
        }
        if !labels.contains(&self.storage.default_volume) {
            return Err(Error::new(
                "invalid_config",
                "default_volume must name a configured volume",
            ));
        }
        let mut watches = BTreeSet::new();
        for watch in &self.watches {
            if watch.source != "huggingface"
                || watch.repo_type != "model"
                || watch.update_policy != "propose"
            {
                return Err(Error::new(
                    "unsupported_policy",
                    "only Hugging Face models with propose updates are implemented",
                ));
            }
            let id = normalize_repo(&watch.repo_id)?;
            validate_revision(&watch.revision)?;
            if !watches.insert((id, &watch.revision)) {
                return Err(Error::new("invalid_config", "duplicate watch"));
            }
        }
        let mut locations = vec![self.catalog_path.clone()];
        locations.extend(self.volumes.iter().map(|volume| volume.path.clone()));
        if locations.iter().any(|path| {
            path.to_string_lossy()
                .split(['/', '\\'])
                .any(|part| matches!(part, "." | ".."))
        }) {
            return Err(Error::new(
                "unsafe_vault_path",
                "vault paths cannot contain dot segments",
            ));
        }
        for (index, path) in locations.iter().enumerate() {
            for other in &locations[index + 1..] {
                if paths_overlap(path, other) {
                    return Err(Error::new(
                        "overlapping_vault_paths",
                        "catalog and volumes need separate, non-overlapping directories",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Deterministic encoding for policy identity (`modelprepper.policy.v2`).
    /// Covers only fields that can change a plan's selection, blockers, or
    /// destination. `watches`, `catalog_path`, non-default `volumes`, and
    /// reserved `transfer.max_parallel_files` are excluded.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        self.validate()?;
        #[derive(Serialize)]
        struct PolicyProjection<'a> {
            domain: &'static str,
            schema_version: u32,
            licenses_allow: Vec<&'a str>,
            default_volume: &'a str,
            default_volume_path: &'a Path,
            max_stored_bytes: u64,
            min_free_bytes: u64,
            max_transfer_bytes_per_period: u64,
            transfer_period: &'a str,
            approval_mode: &'a str,
            files: &'a FilePolicy,
        }
        let mut licenses_allow: Vec<&str> =
            self.licenses.allow.iter().map(String::as_str).collect();
        licenses_allow.sort_unstable();
        let default_volume = self
            .volumes
            .iter()
            .find(|v| v.label == self.storage.default_volume)
            .ok_or_else(|| {
                Error::new(
                    "invalid_config",
                    "default_volume must name a configured volume",
                )
            })?;
        serde_json::to_vec(&PolicyProjection {
            domain: "modelprepper.policy.v2",
            schema_version: self.schema_version,
            licenses_allow,
            default_volume: &default_volume.label,
            default_volume_path: &default_volume.path,
            max_stored_bytes: self.storage.max_stored_bytes,
            min_free_bytes: self.storage.min_free_bytes,
            max_transfer_bytes_per_period: self.transfer.max_transfer_bytes_per_period,
            transfer_period: &self.transfer.period,
            approval_mode: &self.approval.mode,
            files: &self.files,
        })
        .map_err(|e| Error::new("invalid_config", e.to_string()))
    }
}

/// True when either path is the other path or a path inside it.
///
/// Comparison is by component. ASCII case does not distinguish two paths.
/// On Windows, a verbatim `\\?\` prefix does not distinguish a path from the
/// same path without that prefix.
pub(crate) fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left = comparable_path(left);
    let right = comparable_path(right);
    left.starts_with(&right) || right.starts_with(&left)
}

fn comparable_path(path: &Path) -> PathBuf {
    let mut text = String::new();
    for component in path.components() {
        match component {
            std::path::Component::Prefix(prefix) => text.push_str(&prefix_text(&prefix)),
            std::path::Component::RootDir => text.push(std::path::MAIN_SEPARATOR),
            std::path::Component::CurDir => text.push('.'),
            std::path::Component::ParentDir => {
                if !text.is_empty() && !text.ends_with(std::path::MAIN_SEPARATOR) {
                    text.push(std::path::MAIN_SEPARATOR);
                }
                text.push_str("..");
            }
            std::path::Component::Normal(part) => {
                if !text.is_empty() && !text.ends_with(std::path::MAIN_SEPARATOR) {
                    text.push(std::path::MAIN_SEPARATOR);
                }
                text.push_str(&part.to_string_lossy().to_lowercase());
            }
        }
    }
    PathBuf::from(text)
}

#[cfg(windows)]
fn prefix_text(prefix: &std::path::PrefixComponent<'_>) -> String {
    use std::path::Prefix;
    match prefix.kind() {
        Prefix::VerbatimDisk(disk) | Prefix::Disk(disk) => {
            format!("{}:", (disk as char).to_ascii_lowercase())
        }
        Prefix::VerbatimUNC(server, share) | Prefix::UNC(server, share) => format!(
            r"\\{}\{}",
            server.to_string_lossy().to_lowercase(),
            share.to_string_lossy().to_lowercase()
        ),
        Prefix::Verbatim(value) | Prefix::DeviceNS(value) => value.to_string_lossy().to_lowercase(),
    }
}

#[cfg(not(windows))]
fn prefix_text(prefix: &std::path::PrefixComponent<'_>) -> String {
    prefix.as_os_str().to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_directory_names_do_not_overlap() {
        let root = if cfg!(windows) { r"C:\vault" } else { "/vault" };
        let catalog = PathBuf::from(root).join("catalog");
        let catalog_sibling = PathBuf::from(root).join("catalog2");
        let models = PathBuf::from(root).join("models");
        assert!(paths_overlap(&catalog, &catalog));
        assert!(paths_overlap(&catalog, &catalog.join("nested")));
        assert!(!paths_overlap(&catalog, &catalog_sibling));
        assert!(!paths_overlap(&catalog, &models));
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_prefix_and_ascii_case_name_the_same_directory() {
        let plain = PathBuf::from(r"C:\Vault\Catalog");
        let verbatim = PathBuf::from(r"\\?\c:\vault\catalog");
        let nested = PathBuf::from(r"C:\vault\catalog\nested");
        let sibling = PathBuf::from(r"\\?\C:\vault\catalog2");
        assert!(paths_overlap(&plain, &verbatim));
        assert!(paths_overlap(&verbatim, &nested));
        assert!(!paths_overlap(&verbatim, &sibling));
        assert!(paths_overlap(
            &PathBuf::from(r"\\?\UNC\Server\Share\catalog"),
            &PathBuf::from(r"\\server\share\catalog\nested")
        ));
    }
}
