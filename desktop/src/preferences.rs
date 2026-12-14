//! Edit one library preference at a time. Disk and catalog work stays on the worker.
use super::{Job, action, card, note, row, section, title, warning};
use eframe::egui::{TextEdit, Ui, vec2};
use modelprepper::{Config, Error, Result, cli, plan::digest, settings, vault};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    path: PathBuf,
    digest: String,
    vault_id: String,
}

pub struct Settings {
    snapshot: Snapshot,
    fields: Vec<Field>,
    edit: RefCell<Option<Edit>>,
    receipt: Option<String>,
}

struct Field {
    key: &'static str,
    title: &'static str,
    help: &'static str,
    shown: String,
    current: String,
}

struct Edit {
    index: usize,
    input: String,
    reviewing: bool,
}

pub struct Change {
    snapshot: Snapshot,
    key: &'static str,
    value: String,
}

const WINDOW: &str = "download-window";
const HOURS: &str = "Applies to new payload segments and retries. In-flight requests can finish. Source checks still run. Restart an active download to use a new setting.";
const FREQUENCY: &str = "check-frequency";
const TIMES: [(&str, &str); 4] = [
    ("hourly", "Hourly"),
    ("6h", "Every 6 hours"),
    ("daily", "Daily"),
    ("weekly", "Weekly"),
];
const SCHEDULE: &str = "This saves a preference only. It does not start a timer or contact a publisher. Use the CLI to install or update a scheduled check.";
const POLICY: &str = "Changing this limit requires fresh approval before downloads under the new policy. Saved copies stay on disk.";
const LIMIT: usize = 32;

fn changed() -> Error {
    Error::new(
        "settings_changed",
        "The configuration or library changed. Open Settings again before saving.",
    )
}

fn snapshot(path: &Path) -> Result<(Snapshot, Config, Option<u64>)> {
    let path = path.canonicalize().map_err(|_| changed())?;
    let text = cli::read_text(&path)?;
    let config = vault::locate(&Config::parse(&text)?, &path)?;
    let overview = vault::overview(&config)?;
    let vault_id = overview.status.vault_id;
    Ok((
        Snapshot {
            path,
            digest: digest(text.as_bytes()),
            vault_id,
        },
        config,
        overview.summary.recorded_bytes,
    ))
}

pub fn load(path: &Path) -> Result<Box<Settings>> {
    let (snapshot, config, recorded) = snapshot(path)?;
    let view = settings::view(&snapshot.path, &config, recorded);
    let mut fields = Vec::new();
    for item in view.settings {
        let Some(key) = item.key else { continue };
        let (title, help, size) = match key {
            "quota" => (
                "Storage limit per disk",
                "Includes originals and second copies. Usage shown is for the default disk.",
                Some(config.storage.max_stored_bytes),
            ),
            "keep-free" => (
                "Space to keep free",
                "Leave this much room available when saving files.",
                Some(config.storage.min_free_bytes),
            ),
            "weekly-cap" => (
                "Weekly download limit",
                "Limits new payloads per UTC week. Retries can read more. Enter unlimited to remove the cap.",
                Some(config.transfer.max_transfer_bytes_per_period),
            ),
            WINDOW => ("Download hours (UTC)", HOURS, None),
            FREQUENCY => ("Check frequency", SCHEDULE, None),
            _ => continue,
        };
        // Short display sizes may be rounded. Never feed a rounded value back to the editor.
        let current = if key == WINDOW {
            config.schedule.download_window_utc.clone()
        } else if let Some(bytes) = size {
            let short = settings::format_size(bytes);
            if settings::parse_size(&short, key == "weekly-cap").ok() == Some(bytes) {
                short
            } else {
                bytes.to_string()
            }
        } else {
            item.value
                .split_whitespace()
                .next()
                .ok_or_else(changed)?
                .to_string()
        };
        fields.push(Field {
            key,
            title,
            help,
            shown: item.value,
            current,
        });
    }
    Ok(Box::new(Settings {
        snapshot,
        fields,
        edit: RefCell::new(None),
        receipt: None,
    }))
}

fn validate(key: &str, input: &str) -> Result<String> {
    if input.len() > LIMIT || input.chars().any(char::is_control) {
        return Err(Error::new(
            "invalid_setting",
            "Use a short value on one line.",
        ));
    }
    let value = input.trim();
    match key {
        WINDOW => {
            modelprepper::download_window::validate(value)?;
            Ok(value.into())
        }
        FREQUENCY if TIMES.iter().any(|(name, _)| *name == value) => Ok(value.into()),
        "quota" | "keep-free" | "weekly-cap" => {
            let weekly = key == "weekly-cap";
            let bytes = settings::parse_size(value, weekly)?;
            if bytes == 0 && key != "keep-free" {
                return Err(Error::new("invalid_size", "Enter a size above zero."));
            }
            if weekly && bytes == settings::UNLIMITED {
                return Ok("unlimited".into());
            }
            Ok(bytes.to_string())
        }
        _ => Err(Error::new(
            "invalid_setting",
            "Choose a listed setting and value.",
        )),
    }
}

pub fn save(path: &Path, change: Change) -> Result<Box<Settings>> {
    let value = validate(change.key, &change.value)?;
    if path.canonicalize().map_err(|_| changed())? != change.snapshot.path {
        return Err(changed());
    }
    let saved = settings::set_if_unchanged(
        &change.snapshot.path,
        change.key,
        &value,
        &change.snapshot.digest,
        &change.snapshot.vault_id,
    )?;
    let refresh = || {
        Error::new(
            "settings_saved",
            "The setting was saved, but the current view could not be confirmed. Reopen Settings before editing again.",
        )
    };
    let mut updated = load(&change.snapshot.path).map_err(|_| refresh())?;
    let field = updated
        .fields
        .iter()
        .find(|field| field.key == saved.key)
        .ok_or_else(refresh)?;
    if updated.snapshot.vault_id != change.snapshot.vault_id
        || validate(field.key, &field.current).ok().as_ref() != Some(&value)
    {
        return Err(refresh());
    }
    updated.receipt = Some(format!(
        "Saved {}. {}",
        field.title.to_lowercase(),
        if saved.policy_changed {
            POLICY
        } else if field.key == WINDOW {
            HOURS
        } else if field.key == FREQUENCY {
            SCHEDULE
        } else {
            "Download policy is unchanged."
        }
    ));
    Ok(updated)
}

pub fn show(ui: &mut Ui, settings: &Settings, submit: &mut Option<Job>) {
    section(ui, "LIBRARY");
    title(ui, "Settings");
    note(ui, &settings.snapshot.path.display().to_string());
    let mut editing = settings.edit.borrow_mut();
    let Some(edit) = editing.as_mut() else {
        if let Some(receipt) = &settings.receipt {
            note(ui, receipt);
        }
        for (index, field) in settings.fields.iter().enumerate() {
            ui.push_id(field.key, |ui| {
                card(ui, |ui| {
                    let mut edit_button = |ui: &mut Ui| {
                        if ui
                            .button(format!("Edit {}", field.title.to_lowercase()))
                            .clicked()
                        {
                            *editing = Some(Edit {
                                index,
                                input: field.current.clone(),
                                reviewing: false,
                            });
                        }
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            eframe::egui::RichText::new(field.title)
                                .family(super::emphasis())
                                .size(16.),
                        );
                        ui.label(
                            eframe::egui::RichText::new(&field.shown).color(super::colors(ui).ink),
                        );
                    });
                    note(ui, field.help);
                    edit_button(ui);
                })
            });
        }
        return;
    };
    let field = &settings.fields[edit.index];
    let mut close = false;
    card(ui, |ui| {
        ui.heading(field.title);
        row(ui, "Current", &field.shown);
        note(ui, field.help);
        if !edit.reviewing {
            if field.key == FREQUENCY {
                ui.horizontal_wrapped(|ui| {
                    for (name, label) in TIMES {
                        ui.radio_value(&mut edit.input, name.to_string(), label);
                    }
                });
            } else {
                let label = ui
                    .label(if field.key == WINDOW {
                        "Enter UTC hours such as 22:00-06:00, or always. The end time is excluded."
                    } else {
                        "New size, for example 400 GB or 1.5 TB"
                    })
                    .id;
                ui.add(
                    TextEdit::singleline(&mut edit.input)
                        .char_limit(LIMIT)
                        .margin(vec2(10., 8.))
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label);
            }
        }
        match validate(field.key, &edit.input) {
            Err(error) => warning(ui, &error.message),
            Ok(value) if validate(field.key, &field.current).ok().as_ref() == Some(&value) => {
                note(ui, "Choose a different value to review a change.")
            }
            Ok(value) if edit.reviewing => {
                let shown = if let Ok(bytes) = value.parse::<u64>() {
                    format!("{} ({bytes} bytes)", super::bytes(bytes))
                } else {
                    value.clone()
                };
                row(ui, "New value", &shown);
                if !matches!(field.key, FREQUENCY | WINDOW) {
                    warning(ui, POLICY);
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Back to edit").clicked() {
                        edit.reviewing = false;
                    }
                    if action(ui, "Confirm and save") {
                        *submit = Some(Job::SaveSettings(Box::new(Change {
                            snapshot: settings.snapshot.clone(),
                            key: field.key,
                            value,
                        })));
                        close = true;
                    }
                });
            }
            Ok(_) => {
                if action(ui, "Review change") {
                    edit.reviewing = true;
                }
            }
        }
        if ui.button("Cancel").clicked() {
            close = true;
        }
    });
    if close {
        *editing = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("config.toml");
        vault::setup(
            &path,
            Some(&root.join("vault")),
            Some("100MB"),
            Some("1MB"),
            true,
        )
        .unwrap();
        (dir, path)
    }

    fn change(settings: &Settings, key: &'static str, value: &str) -> Change {
        Change {
            snapshot: settings.snapshot.clone(),
            key,
            value: value.into(),
        }
    }

    #[test]
    fn saves_one_exact_setting_at_a_time_and_keeps_frequency_outside_policy() {
        let (_dir, path) = library();
        let mut screen = load(&path).unwrap();
        assert_eq!(screen.fields.len(), 5);
        for (key, value, expected) in [
            ("quota", "123456789", "123456789"),
            ("keep-free", "0", "0"),
            ("weekly-cap", "1.5GB", "1500000000"),
            ("weekly-cap", "unlimited", "unlimited"),
            (WINDOW, "22:30-06:00", "22:30-06:00"),
            (WINDOW, "always", "always"),
            (FREQUENCY, "6h", "6h"),
        ] {
            let before = snapshot(&path).unwrap().1.canonical_bytes().unwrap();
            screen = save(&path, change(&screen, key, value)).unwrap();
            let field = screen.fields.iter().find(|f| f.key == key).unwrap();
            assert_eq!(validate(key, &field.current).unwrap(), expected);
            let after = snapshot(&path).unwrap().1.canonical_bytes().unwrap();
            assert_eq!(before != after, !matches!(key, FREQUENCY | WINDOW));
            assert!(screen.receipt.is_some());
        }
    }

    #[test]
    fn rejects_changed_library_config_and_unlisted_settings_before_writing() {
        let (_dir, path) = library();
        let (_other, other) = library();
        let screen = load(&path).unwrap();
        let original = cli::read_text(&path).unwrap();
        for (key, value) in [
            ("quota", "0"),
            ("keep-free", "unlimited"),
            ("weekly-cap", "-1"),
            (FREQUENCY, "hourly\n"),
            ("downloads-folder", "/tmp"),
        ] {
            assert!(save(&path, change(&screen, key, value)).is_err());
        }
        assert!(validate("quota", &"1".repeat(LIMIT + 1)).is_err());
        assert_eq!(original, cli::read_text(&path).unwrap());
        let try_save = |target: &Path| save(target, change(&screen, "quota", "1GB"));
        let other_before = cli::read_text(&other).unwrap();
        assert!(try_save(&other).is_err());
        assert_eq!(other_before, cli::read_text(&other).unwrap());
        settings::set(&path, "keep-free", "2MB").unwrap();
        let updated = cli::read_text(&path).unwrap();
        assert!(try_save(&path).is_err());
        assert_eq!(updated, cli::read_text(&path).unwrap());
    }
}
