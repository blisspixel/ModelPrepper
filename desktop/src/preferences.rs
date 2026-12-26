//! Edit one library preference at a time. Disk and catalog work stays on the worker.
use super::{Job, Pick, action, card, note, path_input, row, section, title, warning};
use eframe::egui::{Button, Label, Popup, RichText, ScrollArea, TextEdit, Ui, vec2};
use modelprepper::{
    Config, Error, Result, cli,
    plan::digest,
    schedule::{ScheduleReport, ScheduleStatus},
    settings, vault,
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::OnceLock,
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
    schedule: RefCell<SchedulePreview>,
    receipt: Option<String>,
}

#[derive(Default)]
struct SchedulePreview {
    expanded: bool,
    binary: String,
    remembered: Option<bool>,
    report: Option<ScheduleReport>,
    status: Option<ScheduleStatus>,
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
const RETENTION: &str = "retention";
const KEEP_REVISIONS: &str = "keep-revisions";
const STASH_CAP: &str = "stash-cap";
const RETENTION_MODES: [(&str, &str); 2] = [("keep-all", "Keep all"), ("make-room", "Make room")];
const RETENTION_HELP: &str = "Preference saved; automatic deletion remains disabled.";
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
            RETENTION => ("Retention mode", RETENTION_HELP, None),
            KEEP_REVISIONS => ("Keep revisions", RETENTION_HELP, None),
            STASH_CAP => ("Protected stash cap", RETENTION_HELP, None),
            _ => continue,
        };
        // Short display sizes may be rounded. Never feed a rounded value back to the editor.
        let current = if key == WINDOW {
            config.schedule.download_window_utc.clone()
        } else if key == RETENTION {
            config.retention.mode.clone()
        } else if key == KEEP_REVISIONS {
            config.retention.keep_revisions.to_string()
        } else if key == STASH_CAP {
            match config.retention.stash_cap_bytes {
                None => "auto".to_owned(),
                Some(bytes) => {
                    let short = settings::format_size(bytes);
                    if settings::parse_size(&short, false).ok() == Some(bytes) {
                        short
                    } else {
                        bytes.to_string()
                    }
                }
            }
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
        schedule: RefCell::new(SchedulePreview {
            binary: crate::appearance::suggested_cli().unwrap_or_default(),
            ..Default::default()
        }),
        receipt: None,
    }))
}

pub fn preview(path: &Path, binary: &Path) -> Result<Box<Settings>> {
    let mut settings = load(path)?;
    let config = &settings.snapshot.path;
    let report = cli::preview_schedule(config, binary)?;
    if digest(cli::read_text(config)?.as_bytes()) != settings.snapshot.digest {
        return Err(changed());
    }
    *settings.schedule.get_mut() = SchedulePreview {
        expanded: true,
        binary: binary.display().to_string(),
        remembered: None,
        report: Some(report),
        status: None,
    };
    Ok(settings)
}

pub fn check_schedule(path: &Path, binary: &Path) -> Result<Box<Settings>> {
    let mut settings = load(path)?;
    let config = &settings.snapshot.path;
    let status = cli::check_schedule_status(config, binary)?;
    if digest(cli::read_text(config)?.as_bytes()) != settings.snapshot.digest {
        return Err(changed());
    }
    *settings.schedule.get_mut() = SchedulePreview {
        expanded: true,
        binary: binary.display().to_string(),
        remembered: None,
        report: None,
        status: Some(status),
    };
    Ok(settings)
}

fn schedule_panel(ui: &mut Ui, panel: &mut SchedulePreview, submit: &mut Option<Job>) {
    if !panel.expanded {
        return;
    }
    card(ui, |ui| {
        section(ui, "DESIRED SCHEDULE");
        if panel.status.is_none() {
            note(
                ui,
                "Host timer status is unknown until checked. Preview uses saved settings and does not install a timer or contact a publisher.",
            );
        }
        let before = panel.binary.clone();
        path_input(
            ui,
            "Installed ModelPrepper CLI",
            &mut panel.binary,
            "Full path to the CLI",
            Pick::Binary,
        );
        if panel.binary != before {
            panel.remembered = None;
            panel.report = None;
            panel.status = None;
        }
        let trimmed_binary = panel.binary.trim();
        let binary = Path::new(trimmed_binary);
        if trimmed_binary.is_empty() {
            note(
                ui,
                "Choose the separately installed CLI to preview a schedule or check a timer. The desktop archive does not include it.",
            );
        }
        if !trimmed_binary.is_empty() && !binary.is_absolute() {
            warning(ui, "Choose the CLI executable or enter its full path.");
        }
        ui.add_enabled_ui(binary.is_absolute(), |ui| {
            if ui.button("Remember CLI path").clicked() {
                panel.remembered = Some(crate::appearance::remember_cli(trimmed_binary));
            }
            match panel.remembered {
                Some(true) => note(ui, "CLI path saved on this computer."),
                Some(false) => warning(
                    ui,
                    "Could not save this path. Choose the CLI again next time.",
                ),
                None => {}
            }
            ui.horizontal_wrapped(|ui| {
                if action(ui, "Preview schedule") {
                    *submit = Some(Job::PreviewSchedule(binary.to_path_buf()));
                }
                if ui.button("Check host timer").clicked() {
                    *submit = Some(Job::CheckSchedule(binary.to_path_buf()));
                }
            });
        });
        if let Some(status) = &panel.status {
            ui.separator();
            row(ui, "Host timer state", status.state);
            row(
                ui,
                "Matches saved settings",
                if status.matches_config { "Yes" } else { "No" },
            );
            row(
                ui,
                "Next run",
                status.next_run.as_deref().unwrap_or("Unknown"),
            );
            row(
                ui,
                if status.host == modelprepper::schedule::Host::Systemd {
                    "Last trigger"
                } else {
                    "Last run"
                },
                status.last_run.as_deref().unwrap_or("None recorded"),
            );
            note(ui, &status.missed_check_guidance);
        }
        let Some(report) = &panel.report else { return };
        ui.separator();
        row(ui, "Check calendar", &report.calendar);
        row(ui, "Time zone", &report.timezone);
        row(ui, "Download hours (UTC)", &report.download_window_utc);
        row(ui, "Watches", &report.watch_count.to_string());
        row(ui, "Preview digest", &report.preview);
        note(ui, &report.window_advice);
        let bin = report
            .command
            .first()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("modelprepper");
        if let Some(install_cmd) = format_schedule_install_cmd(bin, &report.config, &report.preview)
        {
            note(ui, "Run this command to install the schedule:");
            ui.horizontal_wrapped(|ui| {
                ui.add(Label::new(RichText::new(&install_cmd).monospace()).selectable(true));
                if ui.button("Copy install command").clicked() {
                    ui.ctx().copy_text(install_cmd);
                }
            });
        } else {
            note(
                ui,
                "Path contains control characters; pass these arguments directly without a shell:",
            );
            row(ui, "Executable", bin);
            row(ui, "Configuration", &report.config);
            row(ui, "Preview digest", &report.preview);
        }
        ui.collapsing("Paths and proposed files", |ui| {
            if let Some(cli) = report.command.first() {
                row(ui, "CLI", cli);
            }
            row(ui, "Configuration", &report.config);
            row(ui, "Downloads", &report.stage);
            row(ui, "Working folder", &report.working_directory);
            for file in &report.files {
                row(ui, &file.name, &file.path);
            }
        });
    });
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
        RETENTION => {
            let mode = vault::RetentionMode::parse(value)?;
            Ok(mode.as_str().into())
        }
        KEEP_REVISIONS => {
            let count: usize = value.parse().map_err(|_| {
                Error::new(
                    "invalid_keep_revisions",
                    "Enter a whole number of at least 1.",
                )
            })?;
            if count == 0 {
                return Err(Error::new(
                    "invalid_keep_revisions",
                    "Enter a whole number of at least 1.",
                ));
            }
            Ok(count.to_string())
        }
        STASH_CAP => {
            if value.eq_ignore_ascii_case("auto") {
                return Ok("auto".into());
            }
            let bytes = settings::parse_size(value, false)?;
            if bytes == 0 {
                return Err(Error::new(
                    "invalid_size",
                    "Enter a size above zero or auto.",
                ));
            }
            Ok(bytes.to_string())
        }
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

pub fn preserve_schedule(previous: &Settings, next: &Settings) {
    let prev = previous.schedule.borrow();
    if prev.expanded || !prev.binary.is_empty() {
        let mut target = next.schedule.borrow_mut();
        if target.report.is_none() && target.status.is_none() {
            target.expanded = prev.expanded;
            target.binary = prev.binary.clone();
        } else if target.binary == prev.binary {
            if target.report.is_none() {
                target.report = prev.report.clone();
            }
            if target.status.is_none() {
                target.status = prev.status.clone();
            }
        }
    }
}

pub fn show(ui: &mut Ui, settings: &Settings, submit: &mut Option<Job>) {
    section(ui, "LIBRARY");
    ui.horizontal_wrapped(|ui| {
        title(ui, "Settings");
        if settings.edit.borrow().is_none() {
            let mut panel = settings.schedule.borrow_mut();
            let label = if panel.expanded {
                "Hide schedule preview"
            } else {
                "Show schedule preview"
            };
            if ui.button(label).clicked() {
                panel.expanded = !panel.expanded;
            }
        }
    });
    note(ui, &settings.snapshot.path.display().to_string());
    let mut editing = settings.edit.borrow_mut();
    if ui.is_enabled()
        && !Popup::is_any_open(ui.ctx())
        && ui.input(|i| !i.modifiers.any() && i.key_pressed(eframe::egui::Key::Escape))
    {
        *editing = None;
    }
    let Some(edit) = editing.as_mut() else {
        if let Some(receipt) = &settings.receipt {
            note(ui, receipt);
        }
        schedule_panel(ui, &mut settings.schedule.borrow_mut(), submit);
        for (index, field) in settings.fields.iter().enumerate() {
            ui.push_id(field.key, |ui| {
                card(ui, |ui| {
                    let mut edit_button = |ui: &mut Ui| {
                        if ui
                            .add(Button::new(format!("Edit {}", field.title.to_lowercase())).wrap())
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
            } else if field.key == RETENTION {
                ui.horizontal_wrapped(|ui| {
                    for (name, label) in RETENTION_MODES {
                        ui.radio_value(&mut edit.input, name.to_string(), label);
                    }
                });
            } else {
                let label = ui
                    .label(match field.key {
                        WINDOW => "Enter UTC hours such as 22:00-06:00, or always. The end time is excluded.",
                        KEEP_REVISIONS => "Enter a whole number of at least 1.",
                        STASH_CAP => "Enter a size such as 200 GB, or auto for half of quota.",
                        _ => "New size, for example 400 GB or 1.5 TB",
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
                if !matches!(
                    field.key,
                    FREQUENCY | WINDOW | RETENTION | KEEP_REVISIONS | STASH_CAP
                ) {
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

pub(crate) fn language_section(
    ui: &mut Ui,
    selected_lang: &mut Option<String>,
    unsaved: &mut bool,
) {
    ui.add_space(6.);
    ui.collapsing("Language (offline catalog)", |ui| {
        let report = modelprepper::i18n::languages_report(selected_lang.as_deref());
        note(
            ui,
            &format!(
                "Active: {} ({})  /  {} languages. Only the Add model and recovery locator notices change. App controls stay in English.",
                report.active.native_name,
                report.active.tag,
                report.locales.len()
            ),
        );
        let mut changed = false;
        let lang_label = ui.label("Catalog notice language").id;
        let current_label = format!("{} ({})", report.active.native_name, report.active.tag);
        eframe::egui::ComboBox::from_id_salt("offline_language_picker")
            .width(ui.available_width().min(240.))
            .selected_text(current_label)
            .show_ui(ui, |ui| {
                for loc in &report.locales {
                    let active = loc.tag == report.active.tag;
                    if ui
                        .selectable_label(active, format!("{} ({})", loc.native_name, loc.tag))
                        .clicked()
                    {
                        *selected_lang = Some(loc.tag.to_owned());
                        changed = true;
                    }
                }
            })
            .response
            .labelled_by(lang_label);
        ui.horizontal_wrapped(|ui| {
            if selected_lang.is_some() && ui.button("Follow system locale").clicked() {
                *selected_lang = None;
                changed = true;
            }
            if selected_lang.as_deref() != Some("en") && ui.button("Reset to English").clicked() {
                *selected_lang = Some("en".into());
                changed = true;
            }
        });
        if changed {
            *unsaved = !crate::appearance::persist_language(selected_lang.as_deref());
        }
        if *unsaved {
            warning(
                ui,
                "Could not save language preference to disk; this choice applies only until restart.",
            );
        }
        ui.separator();
        for msg in report.messages.iter().take(4) {
            note(ui, msg.text);
        }
    });
}

pub(crate) fn guide_section(ui: &mut Ui, preview: &mut bool, submit: &mut Option<Job>) {
    section(ui, "ABOUT");
    card(ui, |ui| {
        ui.label(concat!(
            "ModelPrepper Desktop ",
            env!("CARGO_PKG_VERSION"),
            " (MIT license)"
        ));
        note(
            ui,
            "Preview releases stay separate from a future stable release. Opening this window does not check for updates.",
        );
        note(
            ui,
            "Check for updates contacts GitHub Releases only after you press the button. Nothing is downloaded until you choose a folder and confirm.",
        );
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(*preview, "Preview channel").clicked() {
                *preview = true;
            }
            if ui.selectable_label(!*preview, "Stable channel").clicked() {
                *preview = false;
            }
        });
        if action(ui, "Check for updates") {
            *submit = Some(Job::CheckDesktopUpdate { preview: *preview });
        }
        bundled_notices(ui);
    });
    ui.add_space(6.);
    ui.collapsing("Shortcuts, glossary & CLI companion", |ui| {
        card(ui, |ui| {
            ui.strong("What each stage means");
            note(
                ui,
                "Preview: completely offline destination check. No publisher contact, no download.",
            );
            note(
                ui,
                "Review: fetches pinned commit metadata, file inventory, and license/config/policy evidence from Hugging Face without downloading weights or authorizing transfer.",
            );
            note(
                ui,
                "Approve: records a manual grant bound to the saved review, measured connection bounds, destination disk, and policy digest. Approval alone does not start a download until you start fetch or watch.",
            );
            note(
                ui,
                "Local adoption vs downloaded seal vs offline usability: upstream-verified local copies and downloaded seals verify file bytes, not that a model runs offline without a retained runtime and an offline task test.",
            );
            note(
                ui,
                "Protected: pins an exact saved revision into the protected stash. Every saved model stays kept by default.",
            );
            note(
                ui,
                "Retention preview: dry-run pool summary only. Never deletes files or mutates the vault.",
            );
            ui.separator();
            ui.strong("Keyboard shortcuts (when no text field has focus)");
            for (keys, dest) in [
                ("Ctrl/Cmd+1", "Library"),
                ("Ctrl/Cmd+2", "Add model"),
                ("Ctrl/Cmd+3", "Saved reviews"),
                ("Ctrl/Cmd+4", "Source events"),
                ("Ctrl/Cmd+5", "Settings"),
                ("Ctrl/Cmd+R", "Refresh current local view"),
                ("Esc", "Leave a confirmation, preview, or open edit"),
            ] {
                row(ui, keys, dest);
            }
            ui.separator();
            ui.strong("CLI, terminal view & MCP companion commands");
            for (label, short_name, cmd) in [
                ("Read-only terminal view", "tui", "modelprepper tui"),
                ("Read-only MCP stdio server", "mcp", "modelprepper mcp"),
                (
                    "Dry-run retention preview",
                    "retention",
                    "modelprepper retention-preview",
                ),
                (
                    "Bounded Hugging Face search",
                    "discover",
                    "modelprepper discover-hub --search qwen --limit 20",
                ),
                ("Offline languages list", "languages", "modelprepper languages"),
                (
                    "Capability cluster summary",
                    "cluster",
                    "modelprepper cluster",
                ),
                (
                    "Read-only runner hand-off",
                    "runner",
                    "modelprepper runner --plan <PLAN_ID> --target llama-cpp",
                ),
                (
                    "Verify PQ owner signature",
                    "sign-verify",
                    "modelprepper sign verify --bundle <DIR> --policy pq-required",
                ),
            ] {
                ui.push_id(short_name, |ui| {
                    note(ui, label);
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            eframe::egui::Label::new(eframe::egui::RichText::new(cmd).monospace())
                                .selectable(true),
                        );
                        if ui
                            .button(format!("Copy {short_name}"))
                            .on_hover_text(format!("Copy command: {cmd}"))
                            .clicked()
                        {
                            ui.ctx().copy_text(cmd.to_owned());
                        }
                    });
                });
            }
        });
    });
}

pub(crate) fn update_result(
    ui: &mut Ui,
    report: &modelprepper::update::UpdateReport,
    preview: bool,
    folder: &mut String,
    submit: &mut Option<Job>,
) {
    section(ui, "UPDATE");
    title(ui, update_heading(report.status));
    note(ui, update_sentence(report.status));
    if let Some(version) = &report.target_version {
        row(ui, "Release", version);
    }
    if let Some(url) = &report.release_url {
        row(ui, "Release notes", url);
    }
    if let Some(asset) = &report.asset_name {
        row(ui, "Archive", asset);
    }
    if let Some(guidance) = &report.guidance {
        note(ui, guidance);
    }
    if report.status == "update_available" {
        path_input(
            ui,
            "Save the verified archive in",
            folder,
            "Choose an empty folder",
            Pick::Folder,
        );
        let trimmed_folder = folder.trim();
        let folder_abs =
            !trimmed_folder.is_empty() && std::path::Path::new(trimmed_folder).is_absolute();
        if !trimmed_folder.is_empty() && !folder_abs {
            warning(
                ui,
                "Choose an empty destination folder using its full path.",
            );
        }
        note(
            ui,
            "The download is checked against SHA-256 and SHA-512 before it is saved. The current install is not replaced.",
        );
        ui.add_enabled_ui(folder_abs && report.target_tag.is_some(), |ui| {
            if action(ui, "Download verified archive")
                && let Some(tag) = report.target_tag.clone()
            {
                *submit = Some(Job::SaveDesktopUpdate {
                    preview,
                    tag,
                    destination: PathBuf::from(trimmed_folder),
                });
            }
        });
    }
    if ui.button("Back to settings").clicked() {
        *submit = Some(Job::Settings);
    }
    ui.collapsing("Details", |ui| {
        ui.label(format!(
            "{}   current {}",
            report.status, report.current_version
        ));
    });
}

fn update_heading(status: &str) -> &'static str {
    match status {
        "up_to_date" => "You are up to date",
        "update_available" => "A newer release is available",
        "verified" => "Verified archive saved",
        "source_checkout" => "This is a source build",
        "cancelled" => "Update cancelled",
        _ => "Update check finished",
    }
}

fn update_sentence(status: &str) -> &'static str {
    match status {
        "up_to_date" => "This install matches the newest release on the selected channel.",
        "update_available" => {
            "Review the release notes, then save a verified archive. ModelPrepper does not replace itself."
        }
        "verified" => {
            "The checksums matched. Follow the steps below after you close this window. The current install was not changed."
        }
        "source_checkout" => "Rebuild from the source checkout. This check did not contact GitHub.",
        "cancelled" => "Nothing was downloaded and the current install was not changed.",
        _ => "Check the details, then try the check again. The current install was not changed.",
    }
}

fn load_bundled_notices() -> Vec<(&'static str, String)> {
    let Some(exe) = std::env::current_exe().ok() else {
        return Vec::new();
    };
    let dir = resource_dir(&exe);
    let mut loaded = Vec::new();
    for name in ["LICENSE", "THIRD-PARTY-NOTICES.txt", "START-HERE.txt"] {
        let path = dir.join(name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > 262_144 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        loaded.push((name, text));
    }
    loaded
}

fn bundled_notices(ui: &mut Ui) {
    static NOTICES: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();
    let entries = NOTICES.get_or_init(load_bundled_notices);
    if entries.is_empty() {
        note(
            ui,
            "License and notices ship inside the desktop archive. A source build keeps them in the repository.",
        );
        return;
    }
    for (name, text) in entries {
        ui.collapsing(*name, |ui| {
            ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                ui.add(Label::new(text).wrap().selectable(true));
            });
        });
    }
}

fn resource_dir(exe: &Path) -> PathBuf {
    if exe
        .parent()
        .and_then(|parent| parent.file_name())
        .is_some_and(|name| name == "MacOS")
        && let Some(contents) = exe.parent().and_then(|parent| parent.parent())
    {
        return contents.join("Resources");
    }
    exe.parent().unwrap_or(exe).to_path_buf()
}

fn quote_shell_arg(arg: &str) -> String {
    #[cfg(windows)]
    {
        format!("'{}'", arg.replace('\'', "''"))
    }
    #[cfg(not(windows))]
    {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

fn format_schedule_install_cmd(bin: &str, config: &str, preview: &str) -> Option<String> {
    if [bin, config, preview]
        .iter()
        .any(|part| part.chars().any(char::is_control))
    {
        return None;
    }
    Some(format!(
        "{} schedule install --config {} --preview {}",
        quote_shell_arg(bin),
        quote_shell_arg(config),
        quote_shell_arg(preview)
    ))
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

    #[test]
    fn escape_discards_reviewed_settings_without_saving() {
        let (_dir, path) = library();
        let settings = load(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        *settings.edit.borrow_mut() = Some(Edit {
            index: 0,
            input: "2GB".into(),
            reviewing: true,
        });
        let ctx = eframe::egui::Context::default();
        crate::style::install(&ctx);
        let mut submit = None;
        let mut frame = ctx.run_ui(crate::tests::key_input(eframe::egui::Key::Escape), |ui| {
            show(ui, &settings, &mut submit)
        });
        frame.textures_delta.clear();
        assert!(submit.is_none() && settings.edit.borrow().is_none());
        assert_eq!(std::fs::read(path).unwrap(), before);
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
        assert_eq!(screen.fields.len(), 8);
        for (key, value, expected) in [
            ("quota", "123456789", "123456789"),
            ("keep-free", "0", "0"),
            ("weekly-cap", "1.5GB", "1500000000"),
            ("weekly-cap", "unlimited", "unlimited"),
            (WINDOW, "22:30-06:00", "22:30-06:00"),
            (WINDOW, "always", "always"),
            (FREQUENCY, "6h", "6h"),
            (RETENTION, "make-room", "make-room"),
            (KEEP_REVISIONS, "3", "3"),
            (STASH_CAP, "200GB", "200000000000"),
            (STASH_CAP, "auto", "auto"),
        ] {
            let before = snapshot(&path).unwrap().1.canonical_bytes().unwrap();
            screen = save(&path, change(&screen, key, value)).unwrap();
            let field = screen.fields.iter().find(|f| f.key == key).unwrap();
            assert_eq!(validate(key, &field.current).unwrap(), expected);
            let after = snapshot(&path).unwrap().1.canonical_bytes().unwrap();
            assert_eq!(
                before != after,
                !matches!(
                    key,
                    FREQUENCY | WINDOW | RETENTION | KEEP_REVISIONS | STASH_CAP
                )
            );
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

    #[test]
    fn schedule_install_command_quotes_shell_metacharacters_and_rejects_controls() {
        let cmd = format_schedule_install_cmd(
            "/opt/My CLI/modelprepper",
            "/tmp/$(touch pwned)/a'b/config.toml",
            "deadbeef",
        )
        .unwrap();
        assert!(cmd.contains("'/opt/My CLI/modelprepper'"));
        #[cfg(not(windows))]
        assert!(cmd.contains("'/tmp/$(touch pwned)/a'\\''b/config.toml'"));
        #[cfg(windows)]
        assert!(cmd.contains("'/tmp/$(touch pwned)/a''b/config.toml'"));
        assert!(cmd.contains("'deadbeef'"));
        assert!(
            format_schedule_install_cmd("modelprepper", "/tmp/bad\nconfig.toml", "aa").is_none()
        );
    }
}
