//! Plain-language settings: the default config location, human sizes, a view of
//! every setting, and a comment-preserving `settings set`.
use crate::{Config, Error, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::{Path, PathBuf};

/// Environment variable that names the config file for every command.
pub const CONFIG_ENV: &str = "MODELPREPPER_CONFIG";
/// Stored for an unlimited weekly transfer cap. TOML integers stop at i64.
pub const UNLIMITED: u64 = 1_000_000_000_000_000_000;
/// Name of the default staging folder, beside the models folder.
pub const STAGE_DIR_NAME: &str = "modelprepper-stage";

/// The config file used when `--config` is not given.
///
/// `MODELPREPPER_CONFIG` wins. Otherwise the per-user config directory:
/// `%APPDATA%\ModelPrepper` on Windows, `~/Library/Application Support/ModelPrepper`
/// on macOS, and `$XDG_CONFIG_HOME/modelprepper` or `~/.config/modelprepper` elsewhere.
pub fn default_config_path() -> PathBuf {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = env(CONFIG_ENV) {
        return path;
    }
    let dir = if cfg!(windows) {
        env("APPDATA").map(|dir| dir.join("ModelPrepper"))
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|home| home.join("Library/Application Support/ModelPrepper"))
    } else {
        env("XDG_CONFIG_HOME")
            .filter(|dir| dir.is_absolute())
            .or_else(|| env("HOME").map(|home| home.join(".config")))
            .map(|dir| dir.join("modelprepper"))
    };
    dir.unwrap_or_default().join("config.toml")
}

/// Parse a size such as `400GB`, `400 GB`, `1.5 TB`, `500G`, `64 GiB` or a plain
/// byte count. Decimal units are powers of 1000; `KiB` and larger are powers of 1024.
/// `unlimited` is accepted only when `allow_unlimited` is set.
pub fn parse_size(input: &str, allow_unlimited: bool) -> Result<u64> {
    let invalid = || {
        Error::new(
            "invalid_size",
            format!("{input:?} is not a size; write for example 400GB, 1.5TB or 20 GB"),
        )
    };
    let trimmed = input.trim();
    let lower_raw = trimmed.to_ascii_lowercase();
    if matches!(lower_raw.as_str(), "unlimited" | "none" | "no limit") {
        return if allow_unlimited {
            Ok(UNLIMITED)
        } else {
            Err(Error::new(
                "invalid_size",
                "this setting needs a size, for example 400GB",
            ))
        };
    }
    let split = trimmed
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(trimmed.len());
    let (raw_number, raw_unit) = trimmed.split_at(split);
    let number = raw_number.replace('_', "");
    let unit = raw_unit.trim().to_ascii_lowercase();
    let unit = unit.as_str();
    let multiplier: u64 = match unit {
        "" | "b" | "bytes" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "t" | "tb" => 1_000_000_000_000,
        "p" | "pb" => 1_000_000_000_000_000,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        "pib" => 1 << 50,
        _ => return Err(invalid()),
    };
    if number.is_empty() || number.matches('.').count() > 1 {
        return Err(invalid());
    }
    let (whole, fraction) = number.split_once('.').unwrap_or((&number, ""));
    if whole.is_empty() && fraction.is_empty() {
        return Err(invalid());
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().map_err(|_| invalid())?
    };
    let mut bytes = whole.checked_mul(multiplier).ok_or_else(invalid)?;
    if !fraction.is_empty() {
        if multiplier == 1 || fraction.len() > 9 {
            return Err(invalid());
        }
        let digits: u64 = fraction.parse().map_err(|_| invalid())?;
        let scale = 10_u64.pow(u32::try_from(fraction.len()).map_err(|_| invalid())?);
        let part = u128::from(digits) * u128::from(multiplier) / u128::from(scale);
        bytes = bytes
            .checked_add(u64::try_from(part).map_err(|_| invalid())?)
            .ok_or_else(invalid)?;
    }
    if bytes > UNLIMITED {
        return Err(invalid());
    }
    Ok(bytes)
}

/// A short human size: `400 GB`, `1.5 TB`, `unlimited`.
pub fn format_size(bytes: u64) -> String {
    if bytes == UNLIMITED {
        "unlimited".into()
    } else {
        finite_size(bytes)
    }
}

pub(crate) fn finite_size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 5] = [
        (1_000_000_000_000_000, "PB"),
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1_000, "KB"),
    ];
    for (size, unit) in UNITS {
        if bytes >= size {
            let tenths = (u128::from(bytes) * 10 + u128::from(size) / 2) / u128::from(size);
            return if tenths % 10 == 0 {
                format!("{} {unit}", tenths / 10)
            } else {
                format!("{}.{} {unit}", tenths / 10, tenths % 10)
            };
        }
    }
    format!("{bytes} B")
}

/// The exact text written to the config file: a whole unit when exact, otherwise bytes.
pub(crate) fn exact_size(bytes: u64) -> Option<String> {
    if bytes > UNLIMITED {
        return None;
    }
    [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
    ]
    .into_iter()
    .find(|(size, _)| bytes > 0 && bytes.is_multiple_of(*size))
    .map(|(size, unit)| format!("{} {unit}", bytes / size))
}

/// Serde for byte limits: accepts an integer or a size string, writes a size string
/// when exact. The policy digest uses the integer, so either spelling is one policy.
pub mod size {
    use super::*;

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<u64, D::Error> {
        parse(deserializer, false)
    }

    pub fn serialize<S: Serializer>(
        value: &u64,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        write(value, serializer)
    }

    pub(super) fn parse<'de, D: Deserializer<'de>>(
        deserializer: D,
        allow_unlimited: bool,
    ) -> std::result::Result<u64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(u64),
            Text(String),
        }
        match Raw::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "expected a size such as \"400 GB\" or a whole number of bytes",
            )
        })? {
            Raw::Number(value) => Ok(value),
            Raw::Text(text) => parse_size(&text, allow_unlimited)
                .map_err(|error| serde::de::Error::custom(error.message)),
        }
    }

    pub(super) fn write<S: Serializer>(
        value: &u64,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match exact_size(*value) {
            Some(text) => serializer.serialize_str(&text),
            None => serializer.serialize_u64(*value),
        }
    }
}

/// Serde for optional finite sizes (for example `retention.stash_cap_bytes`).
pub mod opt_size {
    use super::*;

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Option<u64>, D::Error> {
        let opt = Option::<toml::Value>::deserialize(deserializer)?;
        match opt {
            None => Ok(None),
            Some(toml::Value::Integer(value)) if value >= 0 => Ok(Some(value as u64)),
            Some(toml::Value::String(text)) => parse_size(&text, false)
                .map(Some)
                .map_err(|error| serde::de::Error::custom(error.message)),
            _ => Err(serde::de::Error::custom(
                "expected a size such as \"250 GB\" or a whole number of bytes",
            )),
        }
    }

    pub fn serialize<S: Serializer>(
        value: &Option<u64>,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match value {
            None => serializer.serialize_none(),
            Some(bytes) => size::write(bytes, serializer),
        }
    }
}

/// Serde for the weekly cap, which also accepts `"unlimited"`.
pub mod size_or_unlimited {
    use super::*;

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<u64, D::Error> {
        size::parse(deserializer, true)
    }

    pub fn serialize<S: Serializer>(
        value: &u64,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        if *value == UNLIMITED {
            serializer.serialize_str("unlimited")
        } else {
            size::write(value, serializer)
        }
    }
}

/// One row of `modelprepper settings`.
#[derive(Debug, Serialize)]
pub struct Setting {
    pub group: &'static str,
    /// Name for `settings set`, when it can be changed there.
    pub key: Option<&'static str>,
    pub label: &'static str,
    pub value: String,
    pub default: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SettingsView {
    pub schema_version: u32,
    pub config_path: PathBuf,
    pub stored_bytes: Option<u64>,
    pub settings: Vec<Setting>,
}

#[derive(Debug, Serialize)]
pub struct SettingChange {
    pub schema_version: u32,
    pub status: &'static str,
    pub config_path: PathBuf,
    pub key: &'static str,
    pub previous: String,
    pub value: String,
    pub policy_changed: bool,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PresetChange {
    pub schema_version: u32,
    pub status: &'static str,
    pub preset: &'static str,
    pub config_path: PathBuf,
    pub policy_changed: bool,
    pub changes: Vec<String>,
    pub note: &'static str,
}

struct Key {
    name: &'static str,
    aliases: &'static [&'static str],
    table: &'static str,
    field: &'static str,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Size { unlimited: bool },
    Folder,
    Frequency,
    DownloadWindow,
    RetentionMode,
    PositiveCount,
    OptSize,
}

const KEYS: &[Key] = &[
    Key {
        name: "quota",
        aliases: &["max-stored", "storage.max_stored_bytes", "max_stored_bytes"],
        table: "storage",
        field: "max_stored_bytes",
        kind: Kind::Size { unlimited: false },
    },
    Key {
        name: "keep-free",
        aliases: &["reserve", "storage.min_free_bytes", "min_free_bytes"],
        table: "storage",
        field: "min_free_bytes",
        kind: Kind::Size { unlimited: false },
    },
    Key {
        name: "weekly-cap",
        aliases: &[
            "download-cap",
            "transfer.max_transfer_bytes_per_period",
            "max_transfer_bytes_per_period",
        ],
        table: "transfer",
        field: "max_transfer_bytes_per_period",
        kind: Kind::Size { unlimited: true },
    },
    Key {
        name: "download-window",
        aliases: &["schedule.download_window_utc", "download_window_utc"],
        table: "schedule",
        field: "download_window_utc",
        kind: Kind::DownloadWindow,
    },
    Key {
        name: "downloads-folder",
        aliases: &[
            "stage",
            "staging-folder",
            "transfer.stage_path",
            "stage_path",
        ],
        table: "transfer",
        field: "stage_path",
        kind: Kind::Folder,
    },
    Key {
        name: "check-frequency",
        aliases: &["frequency", "schedule", "schedule.frequency", "check"],
        table: "schedule",
        field: "frequency",
        kind: Kind::Frequency,
    },
    Key {
        name: "retention",
        aliases: &["retention-mode", "retention.mode"],
        table: "retention",
        field: "mode",
        kind: Kind::RetentionMode,
    },
    Key {
        name: "keep-revisions",
        aliases: &["keep_revisions", "retention.keep_revisions"],
        table: "retention",
        field: "keep_revisions",
        kind: Kind::PositiveCount,
    },
    Key {
        name: "stash-cap",
        aliases: &[
            "stash_cap",
            "stash-cap-bytes",
            "retention.stash_cap_bytes",
            "stash_cap_bytes",
        ],
        table: "retention",
        field: "stash_cap_bytes",
        kind: Kind::OptSize,
    },
];

/// Names accepted by `settings set`, for help and errors.
pub fn settable_names() -> Vec<&'static str> {
    KEYS.iter().map(|key| key.name).collect()
}

fn find_key(name: &str) -> Result<&'static Key> {
    let wanted = name.trim().to_ascii_lowercase().replace('_', "-");
    KEYS.iter()
        .find(|key| {
            key.name == wanted
                || key
                    .aliases
                    .iter()
                    .any(|alias| alias.replace('_', "-") == wanted)
        })
        .ok_or_else(|| {
            Error::new(
                "unknown_setting",
                format!(
                    "{name:?} cannot be set here; settable: {}",
                    settable_names().join(", ")
                ),
            )
        })
}

/// Every setting in plain words. `located` has absolute paths; `stored_bytes` is
/// what sealed copies on the default volume occupy, when the catalog could be read.
pub fn view(config_path: &Path, located: &Config, stored_bytes: Option<u64>) -> SettingsView {
    let defaults = Config::default_for(PathBuf::new(), PathBuf::new());
    let volume = located
        .volumes
        .iter()
        .find(|volume| volume.label == located.storage.default_volume);
    let quota = match stored_bytes {
        Some(used) => format!(
            "{} ({} used)",
            finite_size(located.storage.max_stored_bytes),
            finite_size(used)
        ),
        None => finite_size(located.storage.max_stored_bytes),
    };
    let watched: Vec<String> = located
        .watches
        .iter()
        .map(|watch| {
            let profile = watch.profile.as_deref().unwrap_or(&located.files.profile);
            if profile == crate::config::SELECTED_GGUF_PROFILE && !watch.select.is_empty() {
                format!("{} (GGUF: {})", watch.repo_id, watch.select.join(", "))
            } else {
                watch.repo_id.clone()
            }
        })
        .collect();
    let settings = vec![
        Setting {
            group: "Storage",
            key: None,
            label: "models folder",
            value: volume.map_or_else(String::new, |volume| volume.path.display().to_string()),
            default: None,
            note: Some("moving it is a storage change; see docs/storage.md".into()),
        },
        Setting {
            group: "Storage",
            key: Some("quota"),
            label: "quota",
            value: quota,
            default: Some(finite_size(defaults.storage.max_stored_bytes)),
            note: Some("most space saved copies may use on this disk".into()),
        },
        Setting {
            group: "Storage",
            key: Some("keep-free"),
            label: "keep free",
            value: finite_size(located.storage.min_free_bytes),
            default: Some(finite_size(defaults.storage.min_free_bytes)),
            note: Some("downloads stop before the disk has less free space than this".into()),
        },
        Setting {
            group: "Storage",
            key: None,
            label: "catalog",
            value: located.catalog_path.display().to_string(),
            default: None,
            note: Some("private record of what you keep; back it up with catalog-backup".into()),
        },
        Setting {
            group: "Downloads",
            key: Some("downloads-folder"),
            label: "downloads folder",
            value: located.stage_dir().display().to_string(),
            default: Some(format!("{STAGE_DIR_NAME} beside the models folder")),
            note: Some("partial downloads wait here and resume after an interruption".into()),
        },
        Setting {
            group: "Downloads",
            key: Some("weekly-cap"),
            label: "weekly cap",
            value: format_size(located.transfer.max_transfer_bytes_per_period),
            default: Some(format_size(defaults.transfer.max_transfer_bytes_per_period)),
            note: Some("most bytes downloaded per UTC week; unlimited is allowed".into()),
        },
        Setting {
            group: "Downloads",
            key: Some("download-window"),
            label: "download window (UTC)",
            value: located.schedule.download_window_utc.clone(),
            default: Some(defaults.schedule.download_window_utc.clone()),
            note: Some("when approved downloads can start, e.g. 22:00-06:00 UTC (end excluded) or always".into()),
        },
        Setting {
            group: "Downloads",
            key: None,
            label: "approval",
            value: "manual".into(),
            default: None,
            note: Some("nothing downloads until you approve that exact commit with decide".into()),
        },
        Setting {
            group: "Downloads",
            key: None,
            label: "files kept",
            value: match located.files.profile.as_str() {
                "selected-gguf-v1" => "selected GGUF files",
                _ => "original safetensors weights",
            }
            .into(),
            default: None,
            note: Some("with config, tokenizer, license and notice files".into()),
        },
        Setting {
            group: "Downloads",
            key: None,
            label: "licenses",
            value: located.licenses.allow.join(", "),
            default: None,
            note: Some("only these licenses are accepted for download today".into()),
        },
        Setting {
            group: "Checking",
            key: None,
            label: "watched models",
            value: if watched.is_empty() {
                "none".into()
            } else {
                watched.join(", ")
            },
            default: None,
            note: Some("each watch pass looks for a new commit of these".into()),
        },
        Setting {
            group: "Checking",
            key: Some("check-frequency"),
            label: "check schedule",
            value: crate::schedule::Frequency::parse(&located.schedule.frequency).map_or_else(
                |_| located.schedule.frequency.clone(),
                |frequency| if cfg!(target_os = "macos") {frequency.as_str().into()} else {format!("{} ({} UTC)", frequency.as_str(), frequency.calendar())},
            ),
            default: Some("daily".into()),
            note: Some(
                "hourly, 6h, daily or weekly; runs once you install it with modelprepper schedule install".into(),
            ),
        },
        Setting {
            group: "Network",
            key: None,
            label: "network route",
            value: crate::network::label(located.proxy()).into(),
            default: None,
            note: Some("from [network] proxy or the environment of this process".into()),
        },
        Setting {
            group: "Retention",
            key: Some("retention"),
            label: "retention",
            value: located.retention.mode.clone(),
            default: Some("keep-all".into()),
            note: Some("keep-all or make-room; automatic deletion remains disabled".into()),
        },
        Setting {
            group: "Retention",
            key: Some("keep-revisions"),
            label: "keep revisions",
            value: located.retention.keep_revisions.to_string(),
            default: Some("2".into()),
            note: Some("newest revisions kept per watched model under make-room (min 1)".into()),
        },
        Setting {
            group: "Retention",
            key: Some("stash-cap"),
            label: "stash cap",
            value: located.retention.stash_cap_bytes.map_or_else(
                || format!("auto ({})", finite_size(located.storage.max_stored_bytes / 2)),
                finite_size,
            ),
            default: Some("auto (half of quota)".into()),
            note: Some("protected stash budget; auto uses half of quota".into()),
        },
    ];
    SettingsView {
        schema_version: 1,
        config_path: config_path.to_path_buf(),
        stored_bytes,
        settings,
    }
}

/// Change one setting in the config file, keeping its comments and layout.
/// The whole new file is validated before an atomic replace.
/// Resolve the nearest existing ancestor so a symlinked temp root or a
/// Windows verbatim prefix compares equal to the located paths.
fn resolved(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut current = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(current) {
            return rest.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                current = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

pub fn set(config_path: &Path, name: &str, raw: &str) -> Result<SettingChange> {
    apply_setting(config_path, name, raw, None)
}

/// Commit an edit only if it still describes the same configuration and vault.
pub fn set_if_unchanged(
    config_path: &Path,
    name: &str,
    raw: &str,
    expected_digest: &str,
    vault_id: &str,
) -> Result<SettingChange> {
    apply_setting(config_path, name, raw, Some((expected_digest, vault_id)))
}

fn apply_setting(
    config_path: &Path,
    name: &str,
    raw: &str,
    expected: Option<(&str, &str)>,
) -> Result<SettingChange> {
    let key = find_key(name)?;
    let text = crate::cli::read_text(config_path)?;
    if let Some((expected_digest, _)) = expected
        && crate::plan::digest(text.as_bytes()) != expected_digest
    {
        return Err(Error::new(
            "settings_changed",
            "The configuration changed. Review it again.",
        ));
    }
    let before = Config::parse(&text)?;
    let (value_toml, shown) = match key.kind {
        Kind::Size { unlimited } => {
            let bytes = parse_size(raw, unlimited)?;
            if bytes == 0 && key.field != "min_free_bytes" {
                return Err(Error::new(
                    "invalid_size",
                    "this setting must be above zero",
                ));
            }
            let literal = if unlimited && bytes == UNLIMITED {
                "\"unlimited\"".into()
            } else {
                exact_size(bytes).map_or_else(
                    || bytes.to_string(),
                    |text| toml::Value::String(text).to_string(),
                )
            };
            (
                literal,
                if unlimited {
                    format_size(bytes)
                } else {
                    finite_size(bytes)
                },
            )
        }
        Kind::Frequency => {
            let frequency = crate::schedule::Frequency::parse(raw)?;
            (
                toml::Value::String(frequency.as_str().to_owned()).to_string(),
                frequency.as_str().to_owned(),
            )
        }
        Kind::DownloadWindow => {
            let trimmed = raw.trim();
            crate::download_window::validate(trimmed)?;
            (
                toml::Value::String(trimmed.to_owned()).to_string(),
                trimmed.to_owned(),
            )
        }
        Kind::RetentionMode => {
            let mode = crate::vault::RetentionMode::parse(raw)?;
            (
                toml::Value::String(mode.as_str().to_owned()).to_string(),
                mode.as_str().to_owned(),
            )
        }
        Kind::PositiveCount => {
            let count: usize = raw.trim().parse().map_err(|_| {
                Error::new(
                    "invalid_keep_revisions",
                    "keep-revisions must be a whole number of at least 1",
                )
            })?;
            if count == 0 {
                return Err(Error::new(
                    "invalid_keep_revisions",
                    "keep-revisions must be at least 1; the newest sealed revision is never removed",
                ));
            }
            (count.to_string(), count.to_string())
        }
        Kind::OptSize => {
            let trimmed = raw.trim();
            if trimmed.eq_ignore_ascii_case("auto") {
                (String::new(), "auto".into())
            } else {
                let bytes = parse_size(trimmed, false)?;
                if bytes == 0 {
                    return Err(Error::new(
                        "invalid_size",
                        "stash-cap must be above zero or \"auto\"",
                    ));
                }
                let literal = exact_size(bytes).map_or_else(
                    || bytes.to_string(),
                    |text| toml::Value::String(text).to_string(),
                );
                (literal, finite_size(bytes))
            }
        }
        Kind::Folder => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(Error::new("invalid_path", "name a folder"));
            }
            let path = PathBuf::from(trimmed);
            if !path.is_absolute() {
                return Err(Error::new(
                    "invalid_path",
                    "use an absolute folder path for the downloads folder",
                ));
            }
            (
                toml::Value::String(trimmed.to_owned()).to_string(),
                trimmed.to_owned(),
            )
        }
    };
    let previous = match key.field {
        "max_stored_bytes" => finite_size(before.storage.max_stored_bytes),
        "min_free_bytes" => finite_size(before.storage.min_free_bytes),
        "max_transfer_bytes_per_period" => {
            format_size(before.transfer.max_transfer_bytes_per_period)
        }
        "frequency" => before.schedule.frequency.clone(),
        "download_window_utc" => before.schedule.download_window_utc.clone(),
        "mode" => before.retention.mode.clone(),
        "keep_revisions" => before.retention.keep_revisions.to_string(),
        "stash_cap_bytes" => before
            .retention
            .stash_cap_bytes
            .map_or_else(|| "auto".into(), finite_size),
        _ => before
            .transfer
            .stage_path
            .as_ref()
            .map_or_else(|| "default".into(), |path| path.display().to_string()),
    };
    let updated = if key.kind == Kind::OptSize && value_toml.is_empty() {
        remove_in_toml(&text, key.table, key.field)
    } else {
        set_in_toml(&text, key.table, key.field, &value_toml)?
    };
    let after = Config::parse(&updated)?;
    if key.kind == Kind::Folder {
        let located = crate::vault::locate(&after, config_path)?;
        let requested = located.stage_dir();
        // Do not persist a file or redirected directory which staging cannot own.
        // A not-yet-mounted data disk can still be configured while offline.
        match std::fs::symlink_metadata(&requested) {
            Ok(meta) if meta.is_dir() && !crate::vault::is_link_or_reparse(&meta) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(Error::new(
                    "unsafe_staging_path",
                    "choose a real downloads directory or a new folder on the models disk",
                ));
            }
        }
        let stage = resolved(&requested);
        if crate::config::paths_overlap(&stage, &resolved(&located.catalog_path))
            || located
                .volumes
                .iter()
                .any(|volume| crate::config::paths_overlap(&stage, &resolved(&volume.path)))
        {
            return Err(Error::new(
                "unsafe_staging_path",
                "the downloads folder must be outside the catalog and every models folder",
            ));
        }
    }
    let policy_changed = before.canonical_bytes()? != after.canonical_bytes()?;
    if key.kind == Kind::DownloadWindow
        && (policy_changed || after.schedule.download_window_utc != raw)
    {
        return Err(Error::new(
            "invalid_config",
            "Could not update the download window without changing the vault policy.",
        ));
    }
    let _writer = match expected {
        Some((_, vault)) => Some(crate::vault::lock_reviewed_settings(
            &before,
            config_path,
            vault,
        )?),
        None => crate::vault::lock_settings(&before, config_path)?,
    };
    if crate::cli::read_text(config_path)? != text {
        return Err(Error::new(
            "config_changed",
            "Configuration changed. Read the settings again before saving.",
        ));
    }
    write_atomically(config_path, updated.as_bytes())?;
    Ok(SettingChange {
        schema_version: 1,
        status: "setting_changed",
        config_path: config_path.to_path_buf(),
        key: key.name,
        previous,
        value: shown,
        policy_changed,
        note: if policy_changed {
            Some("reviews saved before this change need approval again before they download; copies already saved stay saved and are still recognized".into())
        } else if key.kind == Kind::DownloadWindow {
            Some("The window limits when new download segments start. Existing approvals and watch schedules stay unchanged.".into())
        } else if matches!(key.kind, Kind::Frequency | Kind::Folder) {
            Some(
                "if the check timer is installed, run modelprepper schedule install to apply it"
                    .into(),
            )
        } else {
            None
        },
    })
}

/// Apply a named non-policy preset atomically, keeping comments and other lines.
pub fn apply_preset(config_path: &Path, name: &str) -> Result<PresetChange> {
    if !name.trim().eq_ignore_ascii_case("prepared") {
        return Err(Error::new(
            "unknown_setting",
            format!("unknown preset {name:?}; available: prepared"),
        ));
    }
    let text = crate::cli::read_text(config_path)?;
    let before = Config::parse(&text)?;
    let mut updated = set_in_toml(&text, "retention", "mode", "\"make-room\"")?;
    updated = set_in_toml(&updated, "retention", "keep_revisions", "2")?;
    updated = remove_in_toml(&updated, "retention", "stash_cap_bytes");
    updated = set_in_toml(&updated, "schedule", "frequency", "\"daily\"")?;
    let after = Config::parse(&updated)?;
    let policy_changed = before.canonical_bytes()? != after.canonical_bytes()?;
    let _writer = crate::vault::lock_settings(&before, config_path)?;
    if crate::cli::read_text(config_path)? != text {
        return Err(Error::new(
            "config_changed",
            "Configuration changed. Read the settings again before saving.",
        ));
    }
    write_atomically(config_path, updated.as_bytes())?;
    Ok(PresetChange {
        schema_version: 1,
        status: "preset_applied",
        preset: "prepared",
        config_path: config_path.to_path_buf(),
        policy_changed,
        changes: vec![
            "retention.mode = make-room".into(),
            "retention.keep_revisions = 2".into(),
            "retention.stash_cap_bytes = auto (half of quota)".into(),
            "schedule.frequency = daily".into(),
        ],
        note: "Automatic deletion remains disabled; keep a replica on separate media and run `modelprepper schedule install` to apply daily checks.",
    })
}

/// Remove `field = ...` inside `[table]` when present, preserving comments and other lines.
pub(crate) fn remove_in_toml(text: &str, table: &str, field: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let is_header = |line: &str| -> bool {
        let clean = strip_comment(line).trim();
        clean.starts_with('[') && clean.ends_with(']')
    };
    let header_name = |line: &str| -> Option<String> {
        let clean = strip_comment(line).trim();
        let inner = clean.strip_prefix('[')?.strip_suffix(']')?;
        if inner.starts_with('[') || inner.ends_with(']') {
            return None;
        }
        Some(inner.trim().to_owned())
    };
    let Some(start) = lines
        .iter()
        .position(|line| header_name(line).as_deref() == Some(table))
    else {
        return text.to_owned();
    };
    let end = (start + 1..lines.len())
        .find(|&i| is_header(&lines[i]))
        .unwrap_or(lines.len());
    let mut removed = false;
    for i in (start + 1..end).rev() {
        let trimmed = lines[i].trim_start();
        if let Some(rest) = trimmed.strip_prefix(field)
            && rest.trim_start().starts_with('=')
        {
            lines.remove(i);
            removed = true;
        }
    }
    if !removed {
        return text.to_owned();
    }
    lines.join(newline) + newline
}

/// Replace or insert `field = value` inside `[table]`, keeping every other line,
/// including comments, and a trailing comment on the changed line.
pub(crate) fn set_in_toml(text: &str, table: &str, field: &str, value: &str) -> Result<String> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    // Track multi-line strings so bracketed lines inside """...""" or '''...''' are not headers.
    let mut multiline_delim: Option<&'static str> = None;
    let mut top_level_mask = Vec::with_capacity(lines.len());
    for line in &lines {
        let in_ml = multiline_delim.is_some();
        let mut idx = 0usize;
        let bytes = line.as_bytes();
        while idx < bytes.len() {
            if let Some(delim) = multiline_delim {
                if line[idx..].starts_with(delim) {
                    if delim == "\"\"\"" && idx > 0 && bytes[idx - 1] == b'\\' {
                        idx += 1;
                        continue;
                    }
                    multiline_delim = None;
                    idx += 3;
                    continue;
                }
                idx += 1;
                continue;
            }
            if line[idx..].starts_with('#') {
                break;
            }
            if line[idx..].starts_with("\"\"\"") {
                multiline_delim = Some("\"\"\"");
                idx += 3;
            } else if line[idx..].starts_with("'''") {
                multiline_delim = Some("'''");
                idx += 3;
            } else if bytes[idx] == b'"' {
                idx += 1;
                let mut esc = false;
                while idx < bytes.len() {
                    if esc {
                        esc = false;
                    } else if bytes[idx] == b'\\' {
                        esc = true;
                    } else if bytes[idx] == b'"' {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
            } else if bytes[idx] == b'\'' {
                idx += 1;
                while idx < bytes.len() {
                    if bytes[idx] == b'\'' {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
            } else {
                idx += 1;
            }
        }
        top_level_mask.push(in_ml);
    }
    let header_name = |index: usize| -> Option<String> {
        if *top_level_mask.get(index)? {
            return None;
        }
        let clean = strip_comment(&lines[index]).trim();
        let inner = clean.strip_prefix('[')?.strip_suffix(']')?;
        if inner.starts_with('[') || inner.ends_with(']') {
            return Some(clean.to_owned());
        }
        Some(inner.trim().to_owned())
    };
    let start = (0..lines.len()).position(|i| header_name(i).as_deref() == Some(table));
    let Some(start) = start else {
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        lines.push(String::new());
        lines.push(format!("[{table}]"));
        lines.push(format!("{field} = {value}"));
        return Ok(lines.join(newline) + newline);
    };
    let end = (start + 1..lines.len())
        .find(|&i| header_name(i).is_some())
        .unwrap_or(lines.len());
    for i in start + 1..end {
        if top_level_mask[i] {
            continue;
        }
        let line = &mut lines[i];
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix(field) else {
            continue;
        };
        let Some(after_eq) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let rhs_trim = after_eq.trim_start();
        if rhs_trim.starts_with("\"\"\"") || rhs_trim.starts_with("'''") {
            return Err(Error::new(
                "config_write_failed",
                "multi-line string setting must be edited directly in config.toml",
            ));
        }
        let indent = &line[..line.len() - trimmed.len()];
        let comment = trailing_comment(after_eq);
        *line = format!("{indent}{field} = {value}{comment}");
        return Ok(lines.join(newline) + newline);
    }
    let mut insert = end;
    while insert > start + 1 && lines[insert - 1].trim().is_empty() {
        insert -= 1;
    }
    lines.insert(insert, format!("{field} = {value}"));
    Ok(lines.join(newline) + newline)
}

/// The line up to an unquoted `#`.
fn strip_comment(line: &str) -> &str {
    // Basic strings ("...") honor backslash escapes; literal strings ('...') do not.
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, c) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..index],
            None => {}
        }
    }
    line
}

/// Whitespace and comment after a value, kept when the value changes.
fn trailing_comment(after_eq: &str) -> String {
    let code = strip_comment(after_eq);
    let rest = &after_eq[code.len()..];
    if rest.is_empty() {
        String::new()
    } else {
        let gap = code.len() - code.trim_end().len();
        format!(
            "{}{rest}",
            if gap == 0 {
                "  "
            } else {
                &code[code.trim_end().len()..]
            }
        )
    }
}

pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let failed = |error: std::io::Error| {
        Error::new(
            "config_write_failed",
            format!("{}: {error}", path.display()),
        )
    };
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
    if let Ok(meta) = std::fs::metadata(path) {
        std::fs::set_permissions(file.path(), meta.permissions()).map_err(failed)?;
    }
    file.write_all(bytes).map_err(failed)?;
    file.as_file().sync_all().map_err(failed)?;
    file.persist(path).map_err(|error| failed(error.error))?;
    crate::vault::sync_directory(dir).map_err(|error| {
        Error::new(
            "config_write_failed",
            format!("{}: {error}", path.display()),
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_parse_in_plain_and_binary_units_and_format_back() {
        assert_eq!(parse_size("400GB", false).unwrap(), 400_000_000_000);
        assert_eq!(parse_size(" 400 gb ", false).unwrap(), 400_000_000_000);
        assert_eq!(parse_size("1.5TB", false).unwrap(), 1_500_000_000_000);
        assert_eq!(parse_size("500G", false).unwrap(), 500_000_000_000);
        assert_eq!(parse_size("64 GiB", false).unwrap(), 64 << 30);
        assert_eq!(parse_size("20_000_000_000", false).unwrap(), 20_000_000_000);
        assert_eq!(parse_size("unlimited", true).unwrap(), UNLIMITED);
        for bad in [
            "",
            "GB",
            "1.2.3GB",
            "-5GB",
            "5 parsecs",
            "1e9",
            "unlimited",
            "un_limited",
            "400 G_B",
            "99999999 PB",
        ] {
            assert!(parse_size(bad, false).is_err(), "{bad}");
        }
        assert!(parse_size("un_limited", true).is_err());
        assert!(parse_size("1.5", false).is_err(), "bytes have no fraction");
        assert_eq!(strip_comment("a = '/x#y' # c"), "a = '/x#y' ");
        assert_eq!(strip_comment("a = 'q\"r' # c"), "a = 'q\"r' ");
        assert_eq!(strip_comment("a = \"x\\\"#\" # c"), "a = \"x\\\"#\" ");
        assert_eq!(format_size(400_000_000_000), "400 GB");
        assert_eq!(format_size(1_500_000_000_000), "1.5 TB");
        assert_eq!(format_size(61_079_793_662), "61.1 GB");
        assert_eq!(format_size(UNLIMITED), "unlimited");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(exact_size(5_000_000_000_000).as_deref(), Some("5 TB"));
        assert_eq!(exact_size(61_079_793_662), None);
    }

    #[test]
    fn large_storage_values_round_trip_without_becoming_an_unlimited_weekly_cap() {
        let mut config = Config::default_for("catalog".into(), "models".into());
        config.storage.max_stored_bytes = UNLIMITED;
        config.storage.min_free_bytes = UNLIMITED + 1;
        config.transfer.max_transfer_bytes_per_period = UNLIMITED;
        let toml = toml::to_string_pretty(&config).unwrap();
        let restored = Config::parse(&toml).unwrap();
        assert_eq!(restored.storage.max_stored_bytes, UNLIMITED);
        assert_eq!(restored.storage.min_free_bytes, UNLIMITED + 1);
        assert!(toml.contains("max_transfer_bytes_per_period = \"unlimited\""));
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, toml).unwrap();
        assert_ne!(set(&path, "quota", "1000PB").unwrap().value, "unlimited");
        assert!(set(&path, "quota", "unlimited").is_err());
    }

    #[test]
    fn a_config_accepts_sizes_as_text_or_numbers_with_one_policy() {
        let text = include_str!("../examples/config.toml").to_owned();
        let numbers = text
            .replace(
                "max_stored_bytes = \"500 GB\"",
                "max_stored_bytes = 500_000_000_000",
            )
            .replace(
                "max_transfer_bytes_per_period = \"5 TB\"",
                "max_transfer_bytes_per_period = 5_000_000_000_000",
            );
        assert_ne!(numbers, text);
        let a = Config::parse(&numbers).unwrap();
        let b = Config::parse(&text).unwrap();
        assert_eq!(a.storage.max_stored_bytes, b.storage.max_stored_bytes);
        assert_eq!(a.canonical_bytes().unwrap(), b.canonical_bytes().unwrap());
        let written = toml::to_string_pretty(&a).unwrap();
        assert!(
            written.contains("max_stored_bytes = \"500 GB\""),
            "{written}"
        );
        assert_eq!(
            Config::parse(&written).unwrap().canonical_bytes().unwrap(),
            a.canonical_bytes().unwrap()
        );
    }

    #[test]
    fn setting_a_value_keeps_comments_and_other_lines() {
        let text = "schema_version = 1\n# my vault\n[storage]\ndefault_volume = \"primary\"\nmax_stored_bytes = 500_000_000_000  # half a terabyte\nmin_free_bytes = 1\n\n[transfer]\nperiod = \"utc-week\" # keep\n";
        let out = set_in_toml(text, "storage", "max_stored_bytes", "\"400 GB\"").unwrap();
        assert!(
            out.contains("max_stored_bytes = \"400 GB\"  # half a terabyte"),
            "{out}"
        );
        assert!(out.contains("# my vault"));
        assert!(out.contains("period = \"utc-week\" # keep"));
        let added = set_in_toml(&out, "transfer", "stage_path", "\"/data/stage # x\"").unwrap();
        assert!(
            added.contains("period = \"utc-week\" # keep\nstage_path = \"/data/stage # x\"\n"),
            "{added}"
        );
        let again = set_in_toml(&added, "transfer", "stage_path", "\"/other\"").unwrap();
        assert!(again.contains("stage_path = \"/other\"\n"), "{again}");
        assert!(!again.contains("# x"), "{again}");
        let new_table = set_in_toml("a = 1\n", "storage", "min_free_bytes", "5").unwrap();
        assert_eq!(new_table, "a = 1\n\n[storage]\nmin_free_bytes = 5\n");
        let crlf = set_in_toml(
            "[storage]\r\nmin_free_bytes = 1\r\n",
            "storage",
            "min_free_bytes",
            "2",
        )
        .unwrap();
        assert_eq!(crlf, "[storage]\r\nmin_free_bytes = 2\r\n");

        // Ignores [table] lookalikes inside multi-line strings and normalizes bracket spacing.
        let tricky = "[ storage ]\nnote = \"\"\"\n[transfer]\n\"\"\"\nmin_free_bytes = 1\n";
        let fixed = set_in_toml(tricky, "storage", "min_free_bytes", "9").unwrap();
        assert!(fixed.contains("min_free_bytes = 9\n"), "{fixed}");
        assert!(fixed.contains("\"\"\"\n[transfer]\n\"\"\""), "{fixed}");
    }

    #[test]
    fn invalid_download_destinations_leave_configuration_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let path = base.join("config.toml");
        let original = include_str!("../examples/config.toml");
        std::fs::write(&path, original).unwrap();
        let reject = |folder: &Path| {
            let error = set(&path, "downloads-folder", folder.to_str().unwrap()).unwrap_err();
            assert_eq!(error.code, "unsafe_staging_path");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        };
        reject(&path);
        let downloads = base.join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        #[cfg(unix)]
        {
            let link = base.join("redirect");
            std::os::unix::fs::symlink(&downloads, &link).unwrap();
            reject(&link);
            std::fs::remove_dir(&downloads).unwrap();
            reject(&link);
            std::fs::create_dir(&downloads).unwrap();
        }
        set(&path, "downloads-folder", downloads.to_str().unwrap()).unwrap();
    }

    #[test]
    fn download_window_is_optional_and_independent_of_check_frequency() {
        let config = Config::default_for("catalog".into(), "models".into());
        let default_text = toml::to_string(&config).unwrap();
        assert!(!default_text.contains("download_window_utc"));
        let mut document = toml::Value::try_from(config).unwrap();
        document.as_table_mut().unwrap().remove("schedule");
        let legacy = toml::to_string(&document).unwrap();
        let before = Config::parse(&legacy).unwrap();
        assert_eq!(before.schedule.download_window_utc, "always");
        let updated = set_in_toml(
            &legacy,
            "schedule",
            "download_window_utc",
            r#""22:00-06:00""#,
        )
        .unwrap();
        let after = Config::parse(&updated).unwrap();
        assert_eq!(after.schedule.frequency, "daily");
        assert_eq!(after.schedule.download_window_utc, "22:00-06:00");
        assert_eq!(
            before.canonical_bytes().unwrap(),
            after.canonical_bytes().unwrap()
        );
        let malformed = updated.replace("22:00-06:00", "22:00-22:00");
        assert_eq!(
            Config::parse(&malformed).unwrap_err().code,
            "invalid_config"
        );
    }

    #[test]
    fn guarded_download_window_edit_checks_config_and_leaves_approvals_intact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("config.toml");
        let setup = crate::vault::setup(
            &path,
            Some(&root.join("vault")),
            Some("1MB"),
            Some("1MB"),
            true,
        )
        .unwrap();
        let vault = setup.vault_id.unwrap();
        let digest = crate::plan::digest(&std::fs::read(&path).unwrap());
        let edit = |value| set_if_unchanged(&path, "download-window", value, &digest, &vault);
        assert_eq!(
            edit("8:00-14:00").unwrap_err().code,
            "invalid_download_window"
        );
        let change = edit("08:00-14:00").unwrap();
        assert_eq!(change.previous, "always");
        assert!(!change.policy_changed);
        assert_eq!(edit("always").unwrap_err().code, "settings_changed");
        let stored = Config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let settings = view(&path, &stored, None);
        let window = settings
            .settings
            .iter()
            .find(|s| s.key == Some("download-window"))
            .unwrap();
        assert_eq!(window.value, "08:00-14:00");
        assert_eq!(window.default.as_deref(), Some("always"));
        let reset = set(&path, "schedule.download_window_utc", "always").unwrap();
        assert_eq!(reset.previous, "08:00-14:00");
        assert_eq!(reset.value, "always");
        assert!(!reset.policy_changed);
    }

    #[test]
    fn settings_set_validates_writes_and_reports_a_policy_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, include_str!("../examples/config.toml")).unwrap();
        let change = set(&path, "quota", "400GB").unwrap();
        assert_eq!(change.key, "quota");
        assert_eq!(change.previous, "500 GB");
        assert_eq!(change.value, "400 GB");
        assert!(change.policy_changed);
        assert!(change.note.unwrap().contains("still recognized"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("max_stored_bytes = \"400 GB\""), "{text}");
        assert!(
            text.contains("# quota: most space saved copies may use"),
            "{text}"
        );
        assert_eq!(
            Config::parse(&text).unwrap().storage.max_stored_bytes,
            400_000_000_000
        );

        let cap = set(&path, "weekly_cap", "unlimited").unwrap();
        assert_eq!(cap.value, "unlimited");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("max_transfer_bytes_per_period = \"unlimited\"  # per UTC week")
        );

        let stage = dir.path().join("dl");
        let folder = set(&path, "downloads-folder", stage.to_str().unwrap()).unwrap();
        assert!(!folder.policy_changed);
        let inside = dir.path().join("models").join("stage");
        let refused = set(&path, "downloads-folder", inside.to_str().unwrap()).unwrap_err();
        assert_eq!(refused.code, "unsafe_staging_path");
        assert_eq!(
            set(&path, "downloads-folder", "relative/dir")
                .unwrap_err()
                .code,
            "invalid_path"
        );
        assert_eq!(set(&path, "quota", "0").unwrap_err().code, "invalid_size");
        assert_eq!(
            set(&path, "quota", "unlimited").unwrap_err().code,
            "invalid_size"
        );
        let often = set(&path, "check-frequency", "6H").unwrap();
        assert_eq!(
            (often.previous.as_str(), often.value.as_str()),
            ("daily", "6h")
        );
        assert!(!often.policy_changed);
        assert!(often.note.unwrap().contains("schedule install"));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("[schedule]\nfrequency = \"6h\"")
        );
        assert_eq!(
            set(&path, "check-frequency", "monthly").unwrap_err().code,
            "invalid_frequency"
        );
        assert_eq!(
            set(&path, "licenses", "gpl").unwrap_err().code,
            "unknown_setting"
        );
        assert!(Config::parse(&std::fs::read_to_string(&path).unwrap()).is_ok());
    }

    #[test]
    fn unlimited_is_only_a_weekly_cap_and_a_root_volume_stages_beside_the_catalog() {
        let text = include_str!("../examples/config.toml");
        let quota = text.replace(
            "max_stored_bytes = \"500 GB\"",
            "max_stored_bytes = \"unlimited\"",
        );
        assert_eq!(Config::parse(&quota).unwrap_err().code, "invalid_config");
        let cap = text.replace(
            "max_transfer_bytes_per_period = \"5 TB\"",
            "max_transfer_bytes_per_period = \"unlimited\"",
        );
        assert_eq!(
            Config::parse(&cap)
                .unwrap()
                .transfer
                .max_transfer_bytes_per_period,
            UNLIMITED
        );

        let root = if cfg!(windows) { "D:\\" } else { "/" };
        let mut config = Config::default_for(
            PathBuf::from(if cfg!(windows) {
                "C:\\vault\\catalog"
            } else {
                "/vault/catalog"
            }),
            PathBuf::from(root),
        );
        let stage = config.stage_dir();
        assert!(
            !stage.starts_with(root) || stage.starts_with(config.catalog_path.parent().unwrap()),
            "{}",
            stage.display()
        );
        assert!(stage.ends_with(STAGE_DIR_NAME));
        config.volumes[0].path = PathBuf::from(if cfg!(windows) {
            "D:\\models"
        } else {
            "/data/models"
        });
        assert_eq!(
            config.stage_dir(),
            PathBuf::from(if cfg!(windows) { "D:\\" } else { "/data" }).join(STAGE_DIR_NAME)
        );
    }

    #[test]
    fn the_default_config_follows_the_environment() {
        let path = default_config_path();
        assert!(path.ends_with("config.toml"), "{}", path.display());
    }

    #[test]
    fn watched_models_name_the_gguf_files_a_watch_keeps() {
        let mut config = Config::parse(include_str!("../examples/config.toml")).unwrap();
        config.watches.push(crate::config::Watch {
            repo_id: "example/model-GGUF".into(),
            profile: Some("selected-gguf-v1".into()),
            select: vec!["model-Q4_K_M.gguf".into()],
            ..config.watches[0].clone()
        });
        let view = view(Path::new("config.toml"), &config, None);
        let watched = view
            .settings
            .iter()
            .find(|setting| setting.label == "watched models")
            .unwrap();
        assert_eq!(
            watched.value,
            "example/model, example/model-GGUF (GGUF: model-Q4_K_M.gguf)"
        );
    }

    #[test]
    fn toml_editor_and_setting_validation_handle_multiline_comments_and_bounds() {
        // Multiline strings, single-quoted hashes, escaping, and missing-table insertion.
        let tricky = "[notes]\r\ntext = \"\"\"line\r\n[storage]\r\nescaped \\\"\"\"\" still inside\r\n\"\"\"\r\nsingle = 'keep # literal'\r\ndouble = \"keep \\\" quote # here\"\r\n";
        let added = set_in_toml(tricky, "storage", "min_free_bytes", "\"5GB\"").unwrap();
        assert!(added.contains("[storage]\r\nmin_free_bytes = \"5GB\""));
        assert!(
            set_in_toml(
                "[notes]\ntext = \"\"\"\nhi\n\"\"\"\n",
                "notes",
                "text",
                "\"ok\""
            )
            .is_err()
        );

        // Setting validation rejects zero max_stored_bytes, empty/relative stage folders, and overlapping folders.
        let dir = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let catalog = root.join("catalog");
        let models = root.join("models");
        let cfg_path = root.join("config.toml");
        let cfg = Config::default_for(catalog.clone(), models.clone());
        crate::vault::initialize(&cfg).unwrap();
        std::fs::write(&cfg_path, toml::to_string(&cfg).unwrap()).unwrap();

        assert_eq!(
            set(&cfg_path, "max_stored_bytes", "0").unwrap_err().code,
            "invalid_size"
        );
        assert_eq!(
            set(&cfg_path, "stage_path", "   ").unwrap_err().code,
            "invalid_path"
        );
        assert_eq!(
            set(&cfg_path, "stage_path", "relative/stage")
                .unwrap_err()
                .code,
            "invalid_path"
        );
        assert_eq!(
            set(&cfg_path, "stage_path", &models.display().to_string())
                .unwrap_err()
                .code,
            "unsafe_staging_path"
        );
        let file_stage = root.join("not-a-dir");
        std::fs::write(&file_stage, b"x").unwrap();
        assert_eq!(
            set(&cfg_path, "stage_path", &file_stage.display().to_string())
                .unwrap_err()
                .code,
            "unsafe_staging_path"
        );
        let ok_win = set(&cfg_path, "download_window_utc", "01:00-03:00").unwrap();
        assert!(!ok_win.policy_changed);
        assert_eq!(ok_win.value, "01:00-03:00");
    }

    #[test]
    fn retention_settings_and_prepared_preset_persist_without_changing_policy() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let cfg_path = root.join("config.toml");
        let cfg = Config::default_for(root.join("catalog"), root.join("models"));
        std::fs::write(
            &cfg_path,
            format!("# owner comment\n{}", toml::to_string_pretty(&cfg).unwrap()),
        )
        .unwrap();

        let mode = set(&cfg_path, "retention", "make-room").unwrap();
        assert!(!mode.policy_changed);
        assert_eq!(mode.value, "make-room");
        assert_eq!(set(&cfg_path, "keep-revisions", "3").unwrap().value, "3");
        assert_eq!(
            set(&cfg_path, "stash-cap", "200GB").unwrap().value,
            "200 GB"
        );
        let parsed = Config::parse(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        let policy = crate::vault::RetentionPolicy::default_for(&parsed);
        assert_eq!(policy.mode, crate::vault::RetentionMode::MakeRoom);
        assert_eq!(policy.keep_revisions, 3);
        assert_eq!(policy.stash_cap_bytes, 200_000_000_000);

        let auto_cap = set(&cfg_path, "stash-cap", "auto").unwrap();
        assert_eq!(auto_cap.value, "auto");
        let parsed = Config::parse(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(parsed.retention.stash_cap_bytes, None);
        assert_eq!(
            crate::vault::RetentionPolicy::default_for(&parsed).stash_cap_bytes,
            parsed.storage.max_stored_bytes / 2
        );

        assert_eq!(
            set(&cfg_path, "retention", "drop-all").unwrap_err().code,
            "invalid_retention_mode"
        );
        assert_eq!(
            set(&cfg_path, "keep-revisions", "0").unwrap_err().code,
            "invalid_keep_revisions"
        );
        assert_eq!(
            set(&cfg_path, "stash-cap", "0").unwrap_err().code,
            "invalid_size"
        );
        assert_eq!(
            apply_preset(&cfg_path, "unknown").unwrap_err().code,
            "unknown_setting"
        );

        let preset = apply_preset(&cfg_path, "prepared").unwrap();
        assert!(!preset.policy_changed);
        assert_eq!(preset.preset, "prepared");
        let saved_text = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(saved_text.contains("# owner comment"));
        let after = Config::parse(&saved_text).unwrap();
        assert_eq!(after.retention.mode, "make-room");
        assert_eq!(after.retention.keep_revisions, 2);
        assert_eq!(after.retention.stash_cap_bytes, None);
        assert_eq!(after.schedule.frequency, "daily");
        let rendered = crate::present::render_preset_change(&preset, false, 80);
        assert!(rendered.contains("prepared"));
        assert!(rendered.contains("Automatic deletion remains disabled"));
    }

    #[test]
    fn remove_in_toml_and_size_helpers_cover_edge_cases() {
        let missing_table = "[storage]\ndefault_volume = \"primary\"\n";
        assert_eq!(
            remove_in_toml(missing_table, "retention", "stash_cap_bytes"),
            missing_table
        );

        let missing_field = "[retention]\nmode = \"keep-all\"\n";
        assert_eq!(
            remove_in_toml(missing_field, "retention", "stash_cap_bytes"),
            missing_field
        );

        let crlf_with_array = concat!(
            "[retention]\r\n",
            "# keep comment\r\n",
            "mode = \"make-room\"\r\n",
            "stash_cap_bytes = \"10 GB\"\r\n",
            "[[volumes]]\r\n",
            "stash_cap_bytes = \"leave-me\"\r\n",
            "[other]\r\n",
            "stash_cap_bytes = \"leave-me-too\"\r\n",
        );
        let cleaned = remove_in_toml(crlf_with_array, "retention", "stash_cap_bytes");
        assert!(cleaned.contains("# keep comment\r\n"));
        assert!(!cleaned.contains("\"10 GB\""));
        assert!(cleaned.contains("\"leave-me\""));
        assert!(cleaned.contains("\"leave-me-too\""));

        assert_eq!(parse_size("1.5 GB", false).unwrap(), 1_500_000_000);
        assert_eq!(parse_size(".5 GB", false).unwrap(), 500_000_000);
        assert_eq!(parse_size("2 KiB", false).unwrap(), 2048);
        assert_eq!(parse_size("3 MiB", false).unwrap(), 3 << 20);
        assert_eq!(parse_size("4 GiB", false).unwrap(), 4 << 30);
        assert_eq!(parse_size("1 TiB", false).unwrap(), 1 << 40);
        assert_eq!(parse_size("1 PiB", false).unwrap(), 1 << 50);
        assert_eq!(parse_size("1 KB", false).unwrap(), 1_000);
        assert_eq!(parse_size("1 MB", false).unwrap(), 1_000_000);
        assert_eq!(parse_size("1 TB", false).unwrap(), 1_000_000_000_000);
        assert_eq!(parse_size("1 PB", false).unwrap(), 1_000_000_000_000_000);
        for bad in [
            "",
            "1.5 B",
            "1.2345678901 GB",
            "1..2 GB",
            ".",
            "10 XB",
            "GB",
        ] {
            assert!(
                parse_size(bad, false).is_err(),
                "expected error for {bad:?}"
            );
        }
        assert_eq!(format_size(UNLIMITED), "unlimited");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1_500_000_000), "1.5 GB");
        assert_eq!(format_size(2_000_000_000), "2 GB");
        assert_eq!(exact_size(UNLIMITED + 1), None);
        assert_eq!(exact_size(12345), None);
        assert_eq!(exact_size(2_000_000_000).as_deref(), Some("2 GB"));

        #[derive(Debug, Deserialize, Serialize, PartialEq)]
        struct OptWrap {
            #[serde(default, with = "opt_size")]
            cap: Option<u64>,
        }
        let int_w: OptWrap = toml::from_str("cap = 1024\n").unwrap();
        assert_eq!(int_w.cap, Some(1024));
        assert!(toml::to_string(&int_w).unwrap().contains("1024"));
        let str_w: OptWrap = toml::from_str("cap = \"2 GB\"\n").unwrap();
        assert_eq!(str_w.cap, Some(2_000_000_000));
        assert!(toml::to_string(&str_w).unwrap().contains("\"2 GB\""));
        let none_w: OptWrap = toml::from_str("").unwrap();
        assert_eq!(none_w.cap, None);
        assert_eq!(toml::to_string(&none_w).unwrap(), "");
        assert!(toml::from_str::<OptWrap>("cap = -1\n").is_err());
        assert!(toml::from_str::<OptWrap>("cap = true\n").is_err());
        assert!(toml::from_str::<OptWrap>("cap = \"nope\"\n").is_err());
    }
}
