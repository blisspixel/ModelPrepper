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
    /// Process-local inspection constraint. Never accepted from or written to TOML.
    #[serde(skip)]
    pub(crate) inspect_only: bool,
    pub schema_version: u32,
    pub catalog_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    pub licenses: Licenses,
    pub storage: Storage,
    pub transfer: Transfer,
    pub approval: Approval,
    pub files: FilePolicy,
    pub volumes: Vec<Volume>,
    #[serde(default)]
    pub watches: Vec<Watch>,
    /// Watch frequency and daily payload window. Neither changes review identity.
    #[serde(default)]
    pub schedule: ScheduleSettings,
    /// Persistent dry-run retention preferences. Not part of policy digest.
    #[serde(default, skip_serializing_if = "RetentionSettings::is_default")]
    pub retention: RetentionSettings,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionSettings {
    /// keep-all or make-room (automatic deletion remains disabled).
    pub mode: String,
    /// Newest revisions kept per watched model under make-room (min 1).
    pub keep_revisions: usize,
    /// Optional stash cap in bytes; None defaults to half of max_stored_bytes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::settings::opt_size"
    )]
    pub stash_cap_bytes: Option<u64>,
}

impl Default for RetentionSettings {
    fn default() -> Self {
        Self {
            mode: "keep-all".into(),
            keep_revisions: 2,
            stash_cap_bytes: None,
        }
    }
}

impl RetentionSettings {
    pub fn is_default(&self) -> bool {
        self.mode == "keep-all" && self.keep_revisions == 2 && self.stash_cap_bytes.is_none()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub proxy: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScheduleSettings {
    /// hourly, 6h, daily or weekly.
    pub frequency: String,
    /// Daily UTC restriction on payload requests, independent of watch frequency.
    #[serde(skip_serializing_if = "crate::download_window::is_always")]
    pub download_window_utc: String,
}

impl Default for ScheduleSettings {
    fn default() -> Self {
        Self {
            frequency: "daily".into(),
            download_window_utc: crate::download_window::ALWAYS.into(),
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub source: String,
    pub repo_type: String,
    pub repo_id: String,
    pub revision: String,
    pub update_policy: String,
    /// File profile for this watch. Omitted means the vault's `[files] profile`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// GGUF paths this watch keeps under `selected-gguf-v1`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub select: Vec<String>,
}

impl Watch {
    /// The file profile and selection this watch applies to its reviews.
    pub fn file_choice(&self) -> FileChoice {
        FileChoice {
            profile: self.profile.clone(),
            select: self.select.clone(),
        }
    }
}

pub const SAFETENSORS_PROFILE: &str = "publisher-safetensors-v1";
pub const SELECTED_GGUF_PROFILE: &str = "selected-gguf-v1";
/// Most GGUF paths one watch or review may name.
pub const MAX_SELECTED_PATHS: usize = 64;

/// True for a file profile this version implements.
pub fn is_known_profile(profile: &str) -> bool {
    matches!(profile, SAFETENSORS_PROFILE | SELECTED_GGUF_PROFILE)
}

/// A file profile and GGUF selection for one review, on top of the vault policy.
/// An empty choice is the vault default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileChoice {
    pub profile: Option<String>,
    pub select: Vec<String>,
}

impl FileChoice {
    /// The stored form: the selection sorted without repeats, and the effective
    /// profile whenever files are named or it differs from the vault default.
    /// Only the vault default profile with no selection is left out, so a default
    /// review document is unchanged, and a named selection keeps one stored form
    /// (and one plan id) when the vault default changes later.
    pub fn normalized(&self, config: &Config) -> (Option<String>, Vec<String>) {
        let mut select = self.select.clone();
        select.sort();
        select.dedup();
        let effective = self.profile.as_deref().unwrap_or(&config.files.profile);
        let profile =
            (!select.is_empty() || effective != config.files.profile).then(|| effective.to_owned());
        (profile, select)
    }
}

impl Config {
    pub fn proxy(&self) -> Option<&str> {
        self.network.as_ref().map(|n| n.proxy.as_str())
    }

    pub fn default_for(catalog: PathBuf, volume: PathBuf) -> Self {
        Self {
            inspect_only: false,
            schema_version: 1,
            catalog_path: catalog,
            network: None,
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
            retention: RetentionSettings::default(),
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
        if let Some(proxy) = self.proxy() {
            crate::network::route(Some(proxy))?;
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
        crate::download_window::validate(&self.schedule.download_window_utc)
            .map_err(|error| Error::new("invalid_config", error.message))?;
        crate::vault::RetentionMode::parse(&self.retention.mode)?;
        if self.retention.keep_revisions == 0 {
            return Err(Error::new(
                "invalid_keep_revisions",
                "keep_revisions must be at least 1; the newest sealed revision is never removed",
            ));
        }
        if self.retention.stash_cap_bytes == Some(0) {
            return Err(Error::new(
                "invalid_size",
                "stash_cap_bytes must be above zero",
            ));
        }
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
        check_profile(&self.files.profile)?;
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
            self.check_file_choice(&watch.file_choice())
                .map_err(|error| {
                    Error::new(
                        if error.code == "unsupported_policy" {
                            error.code
                        } else {
                            "invalid_config"
                        },
                        format!("watch {}: {}", watch.repo_id, error.message),
                    )
                })?;
            // One repository can be watched once per file profile and selection,
            // so an original and a practical GGUF copy can share a commit. Paths
            // that differ only in ASCII case name the same files on many disks.
            let (profile, select) = watch.file_choice().normalized(self);
            let mut select: Vec<String> = select
                .iter()
                .map(|path| path.to_ascii_lowercase())
                .collect();
            select.sort();
            if !watches.insert((id, &watch.revision, profile, select)) {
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
    /// destination. `schedule`, `watches`, `catalog_path`, non-default `volumes`, and
    /// reserved `transfer.max_parallel_files` are excluded. A review with its own
    /// file profile or selection uses `policy_digest_for` instead.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        self.projection(&self.files, &[])
    }

    /// Check a file profile and GGUF selection for one watch or review.
    /// `selected-gguf-v1` named explicitly needs at least one path. A selection
    /// under the safetensors profile is rejected. Paths are safe relative
    /// repository paths, each named once.
    pub fn check_file_choice(&self, choice: &FileChoice) -> Result<()> {
        if let Some(profile) = &choice.profile {
            check_profile(profile)?;
        }
        let effective = choice.profile.as_deref().unwrap_or(&self.files.profile);
        if effective == SAFETENSORS_PROFILE && !choice.select.is_empty() {
            return Err(Error::new(
                "invalid_usage",
                "naming files with select requires profile selected-gguf-v1",
            ));
        }
        if choice.profile.as_deref() == Some(SELECTED_GGUF_PROFILE) && choice.select.is_empty() {
            return Err(Error::new(
                "invalid_usage",
                "profile selected-gguf-v1 needs at least one GGUF path to keep in select",
            ));
        }
        if choice.select.len() > MAX_SELECTED_PATHS {
            return Err(Error::new(
                "invalid_usage",
                format!(
                    "select names at most {MAX_SELECTED_PATHS} GGUF paths; a split set needs only one of its shards"
                ),
            ));
        }
        for path in &choice.select {
            crate::validation::validate_file_path(path)
                .map_err(|error| Error::new("invalid_usage", error.message))?;
            if !path.to_ascii_lowercase().ends_with(".gguf") {
                return Err(Error::new(
                    "invalid_usage",
                    format!("select names GGUF files only: {path:?}"),
                ));
            }
        }
        // Each path once, ignoring ASCII case, and no file used as a folder.
        crate::validation::unique_paths(choice.select.iter().map(String::as_str))
            .map_err(|error| Error::new("invalid_usage", format!("select: {}", error.message)))
    }

    /// This config with one review's file profile applied. `None` keeps the vault's.
    pub fn with_profile(&self, profile: Option<&str>) -> Self {
        let mut copy = self.clone();
        if let Some(profile) = profile {
            copy.files.profile = profile.into();
        }
        copy
    }

    /// Policy digest for one review: the vault policy with that review's file
    /// profile and selection applied. With neither, this is the vault digest.
    pub fn policy_digest_for(&self, profile: Option<&str>, select: &[String]) -> Result<String> {
        let effective = self.with_profile(profile);
        let mut select = select.to_vec();
        select.sort();
        select.dedup();
        Ok(crate::plan::digest(
            &effective.projection(&effective.files, &select)?,
        ))
    }

    fn projection(&self, files: &FilePolicy, select: &[String]) -> Result<Vec<u8>> {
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
            // Omitted when empty, so a default review keeps the vault digest.
            #[serde(skip_serializing_if = "<[String]>::is_empty")]
            select: &'a [String],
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
            files,
            select,
        })
        .map_err(|e| Error::new("invalid_config", e.to_string()))
    }
}

fn check_profile(profile: &str) -> Result<()> {
    if !is_known_profile(profile) {
        return Err(Error::new(
            "unsupported_policy",
            "only publisher-safetensors-v1 and selected-gguf-v1 are implemented",
        ));
    }
    Ok(())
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
    let mut prefix = String::new();
    let mut has_root = false;
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            std::path::Component::Prefix(p) => prefix = prefix_text(&p),
            std::path::Component::RootDir => {
                has_root = true;
                parts.clear();
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if let Some(last) = parts.last()
                    && last != ".."
                {
                    parts.pop();
                } else if !has_root {
                    parts.push("..".into());
                }
            }
            std::path::Component::Normal(part) => {
                parts.push(part.to_string_lossy().to_lowercase());
            }
        }
    }
    let mut text = prefix;
    if has_root {
        text.push(std::path::MAIN_SEPARATOR);
    }
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            text.push(std::path::MAIN_SEPARATOR);
        }
        text.push_str(part);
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

    const EXAMPLE: &str = include_str!("../examples/config.toml");

    fn with_watches(extra: &str) -> Result<Config> {
        Config::parse(&format!("{EXAMPLE}\n{extra}"))
    }

    fn gguf_watch(repo: &str, profile: &str, select: &str) -> String {
        format!(
            "[[watches]]\nsource = \"huggingface\"\nrepo_type = \"model\"\nrepo_id = \"{repo}\"\n\
             revision = \"main\"\nupdate_policy = \"propose\"\n{profile}{select}\n"
        )
    }

    #[test]
    fn a_watch_names_its_own_profile_and_gguf_selection() {
        let config = with_watches(&gguf_watch(
            "example/model-GGUF",
            "profile = \"selected-gguf-v1\"\n",
            "select = [\"q4/model-Q4_K_M.gguf\", \"mmproj-F16.gguf\"]\n",
        ))
        .unwrap();
        let watch = config.watches.last().unwrap();
        assert_eq!(watch.profile.as_deref(), Some(SELECTED_GGUF_PROFILE));
        assert_eq!(watch.select.len(), 2);
        // Watches stay outside the vault digest.
        assert_eq!(
            config.canonical_bytes().unwrap(),
            Config::parse(EXAMPLE).unwrap().canonical_bytes().unwrap()
        );
        // The example's own watch of example/model stays, and two more watches of
        // that repository and revision keep one quant each: an original and two
        // quants of one commit.
        with_watches(&format!(
            "{}{}",
            gguf_watch(
                "example/model",
                "profile = \"selected-gguf-v1\"\n",
                "select = [\"model-Q4_K_M.gguf\"]\n"
            ),
            gguf_watch(
                "example/model",
                "profile = \"selected-gguf-v1\"\n",
                "select = [\"model-Q8_0.gguf\"]\n"
            ),
        ))
        .unwrap();
    }

    #[test]
    fn the_commented_gguf_watch_in_the_example_is_valid() {
        let (head, tail) = EXAMPLE.split_once("# [[watches]]").unwrap();
        let uncommented: String = format!("# [[watches]]{tail}")
            .lines()
            .map(|line| format!("{}\n", line.strip_prefix("# ").unwrap_or(line)))
            .collect();
        let config = Config::parse(&format!("{head}{uncommented}")).unwrap();
        let watch = config.watches.last().unwrap();
        assert_eq!(watch.repo_id, "example/model-GGUF");
        assert_eq!(watch.select, ["model-Q4_K_M.gguf"]);
    }

    #[test]
    fn watch_profile_and_selection_errors_are_reported_before_any_request() {
        let gguf = "profile = \"selected-gguf-v1\"\n";
        for (profile, select, code, text) in [
            (
                "",
                "select = [\"a.gguf\"]\n",
                "invalid_config",
                "requires profile",
            ),
            (
                "profile = \"publisher-safetensors-v1\"\n",
                "select = [\"a.gguf\"]\n",
                "invalid_config",
                "requires profile",
            ),
            (gguf, "", "invalid_config", "at least one GGUF path"),
            (
                gguf,
                "select = []\n",
                "invalid_config",
                "at least one GGUF path",
            ),
            (
                gguf,
                "select = [\"../a.gguf\"]\n",
                "invalid_config",
                "unsafe",
            ),
            (gguf, "select = [\"/a.gguf\"]\n", "invalid_config", "unsafe"),
            (
                gguf,
                "select = [\"dir\\\\a.gguf\"]\n",
                "invalid_config",
                "unsafe",
            ),
            (gguf, "select = [\"\"]\n", "invalid_config", "1..240"),
            (
                gguf,
                "select = [\"LICENSE\"]\n",
                "invalid_config",
                "GGUF files only",
            ),
            (
                gguf,
                "select = [\"a.gguf\", \"a.gguf\"]\n",
                "invalid_config",
                "duplicate or case-colliding",
            ),
            (
                gguf,
                "select = [\"a.gguf\", \"A.GGUF\"]\n",
                "invalid_config",
                "duplicate or case-colliding",
            ),
            (
                gguf,
                "select = [\"a.gguf\", \"a.gguf/b.gguf\"]\n",
                "invalid_config",
                "parent directory",
            ),
            (
                "profile = \"whole-repo-v1\"\n",
                "select = [\"a.gguf\"]\n",
                "unsupported_policy",
                "only publisher-safetensors-v1",
            ),
        ] {
            let error = with_watches(&gguf_watch("example/model-GGUF", profile, select))
                .expect_err(&format!("{profile}{select}"));
            assert_eq!(error.code, code, "{profile}{select}: {}", error.message);
            assert!(
                error.message.contains(text),
                "{profile}{select}: {}",
                error.message
            );
            assert!(
                error.message.contains("example/model-GGUF") || code == "unsupported_policy",
                "{}",
                error.message
            );
        }
        // The same watch twice, spelled with and without the default profile, is a duplicate.
        let base = EXAMPLE.split("[[watches]]").next().unwrap();
        let twice = Config::parse(&format!(
            "{base}{}{}",
            gguf_watch("example/model", "", ""),
            gguf_watch(
                "example/model",
                "profile = \"publisher-safetensors-v1\"\n",
                ""
            ),
        ))
        .unwrap_err();
        assert_eq!(twice.message, "duplicate watch");
        let reordered = Config::parse(&format!(
            "{base}{}{}",
            gguf_watch("example/model", gguf, "select = [\"a.gguf\", \"b.gguf\"]\n"),
            gguf_watch("example/model", gguf, "select = [\"b.gguf\", \"a.gguf\"]\n"),
        ))
        .unwrap_err();
        assert_eq!(reordered.message, "duplicate watch");
        let recased = Config::parse(&format!(
            "{base}{}{}",
            gguf_watch("example/model", gguf, "select = [\"model-Q4_K_M.gguf\"]\n"),
            gguf_watch("example/model", gguf, "select = [\"MODEL-q4_k_m.gguf\"]\n"),
        ))
        .unwrap_err();
        assert_eq!(recased.message, "duplicate watch");
        // A selection is bounded.
        let many = |count: usize| {
            let paths: Vec<String> = (0..count).map(|i| format!("\"m-{i}.gguf\"")).collect();
            format!("select = [{}]\n", paths.join(", "))
        };
        with_watches(&gguf_watch("example/many", gguf, &many(MAX_SELECTED_PATHS))).unwrap();
        let over = with_watches(&gguf_watch(
            "example/many",
            gguf,
            &many(MAX_SELECTED_PATHS + 1),
        ))
        .unwrap_err();
        assert_eq!(over.code, "invalid_config");
        assert!(over.message.contains("at most 64"), "{}", over.message);
        // Under a selected-gguf-v1 vault default, a watch may omit the profile and
        // name files, and a watch with neither keeps the older behavior.
        let gguf_vault = EXAMPLE.replace(
            "profile = \"publisher-safetensors-v1\"",
            "profile = \"selected-gguf-v1\"",
        );
        let base = gguf_vault.split("[[watches]]").next().unwrap();
        Config::parse(&format!(
            "{base}{}{}",
            gguf_watch("example/model", "", ""),
            gguf_watch("example/other", "", "select = [\"a.gguf\"]\n"),
        ))
        .unwrap();
    }

    #[test]
    fn a_named_selection_keeps_one_stored_form_whatever_the_vault_default() {
        let safetensors = Config::parse(EXAMPLE).unwrap();
        let mut gguf = safetensors.clone();
        gguf.files.profile = SELECTED_GGUF_PROFILE.into();
        let stored = (
            Some(SELECTED_GGUF_PROFILE.to_owned()),
            vec!["a.gguf".to_owned(), "b.gguf".to_owned()],
        );
        let explicit = FileChoice {
            profile: Some(SELECTED_GGUF_PROFILE.into()),
            select: vec!["b.gguf".into(), "a.gguf".into()],
        };
        let implicit = FileChoice {
            profile: None,
            ..explicit.clone()
        };
        assert_eq!(explicit.normalized(&safetensors), stored);
        assert_eq!(explicit.normalized(&gguf), stored);
        assert_eq!(implicit.normalized(&gguf), stored);
        // Only the vault default profile with no selection is left out.
        let default = FileChoice::default();
        assert_eq!(default.normalized(&safetensors), (None, Vec::new()));
        assert_eq!(default.normalized(&gguf), (None, Vec::new()));
        let named_default = FileChoice {
            profile: Some(SAFETENSORS_PROFILE.into()),
            select: Vec::new(),
        };
        assert_eq!(named_default.normalized(&safetensors), (None, Vec::new()));
        assert_eq!(
            named_default.normalized(&gguf),
            (Some(SAFETENSORS_PROFILE.to_owned()), Vec::new())
        );
    }

    #[test]
    fn a_review_digest_applies_its_own_profile_and_selection() {
        let config = Config::parse(EXAMPLE).unwrap();
        let vault = crate::plan::digest(&config.canonical_bytes().unwrap());
        assert_eq!(config.policy_digest_for(None, &[]).unwrap(), vault);
        assert_eq!(
            config
                .policy_digest_for(Some(SAFETENSORS_PROFILE), &[])
                .unwrap(),
            vault
        );
        let q4 = config
            .policy_digest_for(
                Some(SELECTED_GGUF_PROFILE),
                &["b.gguf".into(), "a.gguf".into()],
            )
            .unwrap();
        assert_ne!(q4, vault);
        assert_eq!(
            q4,
            config
                .policy_digest_for(
                    Some(SELECTED_GGUF_PROFILE),
                    &["a.gguf".into(), "b.gguf".into(), "a.gguf".into()]
                )
                .unwrap()
        );
        assert_ne!(
            q4,
            config
                .policy_digest_for(Some(SELECTED_GGUF_PROFILE), &["a.gguf".into()])
                .unwrap()
        );
        // Without a selection the GGUF projection is the vault digest of a
        // selected-gguf-v1 vault, so changing the default keeps it equal.
        let mut gguf_vault = config.clone();
        gguf_vault.files.profile = SELECTED_GGUF_PROFILE.into();
        assert_eq!(
            config
                .policy_digest_for(Some(SELECTED_GGUF_PROFILE), &[])
                .unwrap(),
            crate::plan::digest(&gguf_vault.canonical_bytes().unwrap())
        );
        assert_eq!(
            gguf_vault
                .policy_digest_for(None, &["a.gguf".into(), "b.gguf".into()])
                .unwrap(),
            q4
        );
    }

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
        assert!(paths_overlap(
            Path::new("/tmp/../vault/bag"),
            Path::new("/vault")
        ));
        assert!(paths_overlap(
            Path::new("/vault/./sub"),
            Path::new("/vault")
        ));
        assert!(!paths_overlap(
            Path::new("/tmp/../other"),
            Path::new("/vault")
        ));
        assert!(paths_overlap(Path::new("../a"), Path::new("../a/b")));
        assert!(!paths_overlap(Path::new("../../a"), Path::new("../a")));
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
