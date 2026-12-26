#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod appearance;
mod details;
mod engine;
mod inspection;
mod local;
mod navigation;
mod pages;
mod preferences;
mod recovery;
mod replica;
mod restore;
mod style;
mod tools;
mod transfer;

use eframe::egui::{self, *};
use engine::{Job, Operation, Report, Reviewed};
use modelprepper::vault;
use pages::library;
use std::{sync::mpsc, time::Duration};
use style::*;
use transfer::Work;

fn main() -> eframe::Result {
    // Packaging checks run without a display. GUI-subsystem builds on Windows
    // may not have a console, so the version check also works by exit status.
    let mut args = std::env::args_os().skip(1);
    let arg = args.next();
    let version = env!("CARGO_PKG_VERSION");
    if arg.as_deref() == Some("--version".as_ref()) {
        println!("modelprepper-desktop {version}");
        return Ok(());
    }
    if arg.as_deref() == Some("--check-version".as_ref()) {
        if args.next().as_deref() != Some(version.as_ref()) || args.next().is_some() {
            std::process::exit(1);
        }
        return Ok(());
    }
    let smoke = arg.as_deref() == Some("--smoke-test".as_ref());
    eframe::run_native(
        "ModelPrepper",
        eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_icon(window_icon())
                .with_inner_size([1120., 800.])
                .with_min_inner_size([360., 360.]),
            ..Default::default()
        },
        Box::new(move |cc| {
            install(&cc.egui_ctx);
            let mut desktop = Desktop::new(smoke);
            desktop.appearance = appearance::Appearance::load(&cc.egui_ctx);
            // Prefill the returning-user view without opening or migrating a catalog.
            desktop.opening = std::path::Path::new(&desktop.forms.config).is_file();
            Ok(Box::new(desktop))
        }),
    )
}

type ResultMessage = Result<Report, String>;

#[derive(Default, PartialEq, Debug)]
enum Closing {
    #[default]
    Open,
    Ask,
    Wait,
}

fn error_advice(error: &str) -> &str {
    let Some((code, message)) = error.split_once(": ").filter(|(code, _)| {
        !code.is_empty()
            && code
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }) else {
        return error;
    };
    if matches!(code, "replica_cancelled" | "verification_cancelled") {
        return message;
    }
    match code {
        "setup_changed" => {
            "Storage or settings changed. Reconnect the original disk and preview storage again."
        }
        "config_not_found" => {
            "The configuration is missing. Browse to the saved configuration to open this vault."
        }
        "config_unreadable" | "config_write_failed" | "invalid_config" => {
            "Could not read or write the configuration file. Check its path and permissions."
        }
        "tool_restore_incomplete" => {
            "Restoration stopped. Leave the partial folder in place. Preview the restore again in a different parent folder."
        }
        "input_read_failed" | "snapshot_unreadable" | "filesystem_unreadable" => {
            "Could not read the file or folder. Check its location and permissions or browse to select it again."
        }
        "writer_busy" | "backup_busy" => {
            "Another operation is using the vault. Wait for it to finish, then try again."
        }
        "volume_unavailable" => {
            "The storage disk is unavailable. Reconnect the original disk and try again."
        }
        "source_unavailable"
        | "source_read_failed"
        | "source_status"
        | "access_restricted"
        | "repository_not_found_or_private"
        | "revision_not_found" => {
            "Could not reach the publisher or access that repository revision. Check your connection and network settings before trying again."
        }
        "release_unavailable"
        | "release_not_found"
        | "checksums_unavailable"
        | "release_asset_unavailable" => {
            "Could not reach GitHub Releases or read the release files. Check your connection and network settings. Nothing was changed."
        }
        "no_stable_release" => {
            "No stable release is published yet. Choose the preview channel to check preview releases."
        }
        "no_preview_release" => "No preview release was found. The stable channel stays separate.",
        "checksum_mismatch" | "checksums_invalid" => {
            "The archive did not match its published checksums. Nothing was saved and the current install was not changed."
        }
        "release_rate_limited" => {
            "GitHub is limiting release checks. Wait before trying again. Nothing was changed."
        }
        "channel_mismatch" | "prerelease_rejected" => {
            "That release is on the other channel. Switch channels and check again. Nothing was changed."
        }
        "update_destination_exists" => {
            "That folder already contains this archive. Choose a different folder. Nothing was replaced."
        }
        "invalid_output" | "output_exists" => {
            "Choose a new or empty destination path with its full path."
        }
        "settings_saved" => "The setting was saved. Reopen Settings to see the current values.",
        "insufficient_space" | "storage_ceiling_reached" => {
            "There is too little usable space. Check free space and storage limits in Settings."
        }
        "catalog_upgrade_required" => {
            "This catalog uses an earlier schema version. Back up the catalog before opening it for upgrade."
        }
        "catalog_exists" => {
            "A catalog already exists at that path. Choose Open existing or select an empty folder."
        }
        "catalog_failed"
        | "invalid_catalog"
        | "unsupported_catalog_filesystem"
        | "checkpoint_journal_failed" => {
            "Could not open or update the catalog database on this filesystem. Check permissions and free space."
        }
        "symlink_rejected" | "unsafe_vault_path" | "unsafe_path" => {
            "A symlink, reparse point, or unsafe path segment was found. Choose an ordinary local folder."
        }
        "invalid_proxy" | "invalid_url" | "invalid_redirect" | "untrusted_url" => {
            "The proxy, URL, or redirect is invalid or unsupported. Check network settings before trying again."
        }
        "invalid_manifest" | "unsupported_manifest_schema" => {
            "The recovery manifest could not be read or uses an unsupported format. Check the file before trying again."
        }
        "invalid_discovery_query"
        | "invalid_discovery_snapshot"
        | "invalid_discovery"
        | "unsupported_discovery_schema" => {
            "Check the discovery query or snapshot file before trying again."
        }
        "unsupported_platform" => {
            "Release updates are not available for this operating system or architecture."
        }
        "release_invalid"
        | "release_mismatch"
        | "release_read_failed"
        | "archive_invalid"
        | "version_mismatch" => {
            "The release metadata or archive could not be verified. Nothing was saved and the current install was not changed."
        }
        "plan_not_stored" | "proposal_not_found" => {
            "That record is no longer in the catalog. Refresh the library or saved reviews."
        }
        "destination_conflict" => {
            "The destination folder already exists or conflicts with another path. Choose a different folder."
        }
        "vault_not_ready" | "vault_changed" => {
            "Check the vault configuration and connected disks, then refresh the library."
        }
        "replica_changed"
        | "settings_changed"
        | "invalid_volume_identity"
        | "unknown_volume"
        | "destination_changed" => {
            "The disk, library, or saved configuration changed. Refresh Library or Settings and retry."
        }
        "stale_policy" | "review_changed" | "preview_changed" | "grant_dropped" => {
            "Settings or review state changed. Refresh and review again before continuing."
        }
        "approval_required" => "Approve the saved review before starting a download.",
        "copy_blocked" | "proposal_rejected" => {
            "This review cannot be copied or approved in its current state. Check the review details."
        }
        "source_unverified" => "Connect the original disk and verify the files before continuing.",
        "verification_inconsistent"
        | "hash_mismatch"
        | "size_mismatch"
        | "missing_hash"
        | "missing_evidence_digest" => {
            "File contents or publisher digests did not match the saved selection. Verify files on disk before continuing."
        }
        "bundle_changed" => "This folder now identifies another selection. Verify the copy again.",
        "not_sealed" => "Complete and verify the preserved copy before repeating this action.",
        "invalid_source" | "path_not_found" | "missing_parent" | "missing_home" => {
            "The selected local folder could not be found. Choose an existing folder with its full path."
        }
        "invalid_backup_root" => {
            "Enter the full path to an empty backup folder on another disk, or leave it blank."
        }
        "invalid_tool_folder" => {
            "Choose an ordinary local folder outside the vault using its full path."
        }
        "invalid_setting" | "invalid_size" | "invalid_limit" | "invalid_budget" => {
            "Enter a supported setting value or size above zero."
        }
        "size_overflow" => "The combined file sizes exceed the supported limit.",
        "invalid_snapshot" | "snapshot_write_failed" => {
            "The catalog snapshot file could not be read or saved. Check its path and permissions."
        }
        "invalid_inventory"
        | "invalid_layout"
        | "invalid_proposal"
        | "invalid_selection"
        | "invalid_version"
        | "invalid_kit"
        | "invalid_recipe"
        | "invalid_measurement"
        | "invalid_usage"
        | "invalid_path"
        | "invalid_clock"
        | "invalid_collection"
        | "invalid_encoding"
        | "invalid_license_encoding"
        | "metadata_too_large" => {
            "A record, layout, or input exceeded limits or could not be parsed. Refresh and inspect the details."
        }
        "seal_interrupted"
        | "staging_io_failed"
        | "vault_io_failed"
        | "read_failed"
        | "output_failed"
        | "export_failed"
        | "serialize_failed"
        | "update_io_failed"
        | "source_remove_failed"
        | "tui_io_failed" => {
            "A local file operation stopped before completion. Check disk space and permissions before retrying."
        }
        "schedule_not_installed" | "schedule_unreadable" => {
            "Could not inspect the host timer or task schedule."
        }
        "signature_missing" => "No owner signature file was found in this bundle folder.",
        "signature_invalid" => {
            "The owner signature did not verify or the bundle manifest or history chain changed."
        }
        "signature_key_mismatch" => {
            "The signer key does not match the expected key ID, public key, or trust anchor."
        }
        "signature_key_revoked" => {
            "The signer key is marked revoked in the selected trust anchor file."
        }
        "signature_policy_rejected" => {
            "The signature algorithm or key expiry does not meet the selected verification policy."
        }
        "invalid_trust_anchor" => {
            "The trust anchor JSON file could not be read or failed validation."
        }
        "unsupported_algorithm" => "The signing algorithm is not supported by this version.",
        "key_not_found" | "invalid_key_file" => {
            "The signing key file could not be read or is not in a supported format."
        }
        "worker_failed" => {
            "Could not start the background worker. Check system resources and try again."
        }
        _ => {
            "The operation did not finish as expected. Check the details and refresh the current view before retrying."
        }
    }
}

struct Pending {
    receive: mpsc::Receiver<ResultMessage>,
    label: &'static str,
    download: Option<(String, transfer::Progress)>,
    files: Option<(Work, transfer::Progress)>,
}

#[derive(Default)]
struct Forms {
    config: String,
    root: String,
    budget: String,
    reserve: String,
    source: String,
    revision: String,
    select: String,
    discover_search: String,
    discover_filter: String,
    discover_snapshot_path: String,
    link_model_plan: String,
    link_tool_plan: String,
    link_note: String,
    news_feed_path: String,
    locator_manifest_path: String,
    locator_plan: String,
    locator_is_index: bool,
    language_override: Option<String>,
    language_unsaved: bool,
    backup: String,
    snapshot: String,
    snapshot_sha256: String,
    backup_root: String,
    local: String,
    filter: String,
    update_preview: bool,
    update_folder: String,
    tools: tools::Input,
    disk_label: String,
    disk_folder: String,
}

#[derive(Default)]
enum Page {
    #[default]
    Start,
    Tools,
    Restore(restore::Input),
    Add,
    Report(Box<Report>),
    Confirm(Box<Reviewed>, Operation),
    Reopen(String, Operation),
    Disk(String),
    Backup(String),
    Local(Box<Reviewed>),
    RetryLocal(String),
}

#[derive(Default)]
struct Desktop {
    appearance: appearance::Appearance,
    forms: Forms,
    starter: Option<Option<modelprepper::fit::StarterReport>>,
    opening: bool,
    in_vault: bool,
    page: Page,
    pending: Option<Pending>,
    closing: Closing,
    error: Option<String>,
    scroll_id: u64,
    last_focused: Option<Id>,
    smoke: bool,
}

impl Desktop {
    fn new(smoke: bool) -> Self {
        Self {
            forms: Forms {
                config: modelprepper::settings::default_config_path()
                    .to_str()
                    .unwrap_or_default()
                    .into(),
                revision: "main".into(),
                language_override: appearance::load_language(),
                update_preview: true,
                ..Default::default()
            },
            smoke,
            ..Default::default()
        }
    }
    fn navigate(&mut self, page: Page) {
        self.page = page;
        self.scroll_id += 1;
        self.last_focused = None;
        self.error = None;
    }
    fn submit(&mut self, ctx: &Context, job: Job) {
        if self.pending.is_some() {
            return;
        }
        let label = match &job {
            Job::Act(_, Operation::Fetch) => "Downloading or recovering a copy",
            Job::Act(_, _) => "Recording your decision",
            Job::ReplicaOptions(_) => "Checking the original files before choosing a backup disk",
            Job::Replica(_) => "Copying and verifying the second copy. Keep both disks connected.",
            Job::CheckLocal(..) => "Checking the folder against the saved review",
            Job::CopyLocal(_) => "Rechecking and copying matching files into the vault",
            Job::Register(_) => "Registering the backup disk",
            Job::Backup { .. } => "Saving and checking the catalog backup",
            Job::Recover(_) => {
                "Rebuilding catalog records and checking file hashes. Keep every disk connected."
            }
            Job::RestoreSnapshot { .. } => "Checking and restoring the catalog snapshot",
            Job::CheckSchedule(_) => "Checking the host scheduler without changing it",
            Job::SaveSettings(_) => "Saving the reviewed setting",
            Job::Create(_) => "Creating the vault",
            Job::Inspect { .. } => "Checking GGUF structure without loading the model",
            Job::Tools { confirm: None, .. } => "Measuring and hashing local tool files",
            Job::Tools { .. } => "Rechecking and saving the reviewed tool files",
            Job::RestoreTools { confirm: None, .. } => {
                "Checking saved tools and the new folder location"
            }
            Job::RestoreTools { .. } => "Rechecking and copying saved tools",
            Job::Verify { .. } => "Hashing files on disk. Large models can take a while.",
            Job::SetProtect { protect: true, .. } => "Pinning revision in the protected stash",
            Job::SetProtect { protect: false, .. } => "Removing explicit protection pin",
            Job::RetentionPreview => "Evaluating retention pools in dry-run mode",
            Job::ToolLinks { verify: false } => "Reading recorded model-to-tool links",
            Job::ToolLinks { verify: true } => "Verifying linked models and tool sets on disk",
            Job::LinkTools { .. } => "Recording model-to-tool link in catalog",
            Job::DiscoverHub(_) => "Running bounded Hugging Face model search",
            Job::LoadDiscoverySnapshot { .. } => "Loading saved discovery snapshot offline",
            Job::NewsCheck { .. } => "Reading local model news feed offline",
            Job::VerifyLocator { .. } => "Qualifying offline recovery locator manifest",
            Job::VerifyLocatorIndex { .. } => "Qualifying multi-locator recovery index",
            Job::RunnerHandoff { .. } => "Preparing read-only runner hand-off commands",
            Job::VerifySignature { .. } => "Verifying owner bundle signature offline",
            Job::CheckDesktopUpdate { .. } => "Checking GitHub Releases",
            Job::SaveDesktopUpdate { .. } => "Downloading and verifying the desktop archive",
            Job::Review(_) => "Requesting evidence from Hugging Face",
            _ => "Reading local storage",
        };
        let path = std::path::PathBuf::from(self.forms.config.trim());
        if !path.is_absolute() {
            self.error = Some("Enter the full path to a configuration file.".into());
            return;
        }
        let (send, receive) = mpsc::sync_channel(1);
        let progress = transfer::Progress::default();
        let download = match &job {
            Job::Act(review, Operation::Fetch) => Some((
                review.review.inventory.source.repo_id.clone(),
                progress.clone(),
            )),
            _ => None,
        };
        let files = match &job {
            Job::Verify { .. } | Job::ReplicaOptions(_) => Some(Work::Verify),
            Job::Replica(_) => Some(Work::Replica),
            Job::CheckLocal(..) | Job::CopyLocal(_) => Some(Work::Bytes("Current file")),
            Job::RestoreSnapshot { .. } => Some(Work::Bytes("Snapshot verification")),
            Job::Recover(_) => Some(Work::Bundles),
            Job::Tools {
                confirm: Some(_), ..
            } => Some(Work::SaveTools),
            Job::RestoreTools {
                confirm: Some(_), ..
            } => Some(Work::RestoreTools),
            Job::Tools { .. } | Job::RestoreTools { .. } => Some(Work::CheckTools),
            _ => None,
        }
        .map(|work| (work, progress.clone()));
        let wake = ctx.clone();
        match std::thread::Builder::new()
            .name("vault".into())
            .spawn(move || {
                let _ = send.send(engine::run(&path, job, move |done, total| {
                    progress.checkpoint(done, total)
                }));
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.error = None;
                self.pending = Some(Pending {
                    receive,
                    label,
                    download,
                    files,
                });
                self.scroll_id += 1;
            }
            Err(err) => self.error = Some(format!("worker_failed: {err}")),
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(pending) = &self.pending else { return };
        let outcome = match pending.receive.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => {
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    if self.closing != Closing::Wait {
                        self.closing = Closing::Ask;
                        self.scroll_id += 1;
                    }
                }
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The operation stopped. Check the vault before retrying.".into())
            }
        };
        self.pending = None;
        if std::mem::take(&mut self.closing) == Closing::Wait
            && (outcome.is_ok()
                || matches!(
                    &outcome,
                    Err(e) if e.starts_with("transfer_paused: ")
                        || e.starts_with("verification_cancelled: ")
                        || e.starts_with("replica_cancelled: ")
                ))
        {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        match outcome {
            Ok(Report::Review(review)) if matches!(&self.page,Page::RetryLocal(id) if id == &review.plan_id) =>
            {
                self.navigate(Page::Local(review));
            }
            Ok(report) => {
                if let (Page::Report(prev), Report::Settings(next_settings)) = (&self.page, &report)
                    && let Report::Settings(prev_settings) = prev.as_ref()
                {
                    preferences::preserve_schedule(prev_settings, next_settings);
                }
                if matches!(report, Report::Library(_)) {
                    self.in_vault = true;
                }
                if let Report::ToolLinks(view) = &report {
                    if !view
                        .models
                        .iter()
                        .any(|(id, _)| id == &self.forms.link_model_plan)
                    {
                        self.forms.link_model_plan.clear();
                    }
                    if !view
                        .tools
                        .iter()
                        .any(|(id, _)| id == &self.forms.link_tool_plan)
                    {
                        self.forms.link_tool_plan.clear();
                    }
                    if view.linked {
                        self.forms.link_note.clear();
                    }
                }
                self.navigate(Page::Report(Box::new(report)));
            }
            Err(error) => {
                self.error = Some(
                    error
                        .strip_prefix("transfer_paused: ")
                        .unwrap_or(&error)
                        .to_owned(),
                );
                self.scroll_id += 1;
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.poll(ui.ctx());
        let busy = self.pending.is_some();
        let mut submit = None;
        if self.in_vault && !busy && !ui.ctx().text_edit_focused() && !Popup::is_any_open(ui.ctx())
        {
            let nav_key = ui.ctx().input_mut(|i| {
                let mut matched = None;
                i.events.retain(|event| {
                    if matched.is_none()
                        && let Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } = event
                        && modifiers.command
                        && !modifiers.shift
                        && !modifiers.alt
                        && (!modifiers.mac_cmd || !modifiers.ctrl)
                    {
                        matched = match key {
                            Key::Num1 => Some(1u8),
                            Key::Num2 => Some(2),
                            Key::Num3 => Some(3),
                            Key::Num4 => Some(4),
                            Key::Num5 => Some(5),
                            Key::R => Some(6),
                            _ => None,
                        };
                        if matched.is_some() {
                            return false;
                        }
                    }
                    true
                });
                matched
            });
            match nav_key {
                Some(1) => submit = Some(Job::Open),
                Some(2) => self.navigate(Page::Add),
                Some(3) => submit = Some(Job::List(None)),
                Some(4) => submit = Some(Job::Events),
                Some(5) => submit = Some(Job::Settings),
                Some(6) => {
                    submit = match &self.page {
                        Page::Report(r) => match r.as_ref() {
                            Report::Library(_) => Some(Job::Open),
                            Report::List(_) => Some(Job::List(None)),
                            Report::Events(_) => Some(Job::Events),
                            Report::Settings(_) => Some(Job::Settings),
                            Report::Retention(_) => Some(Job::RetentionPreview),
                            Report::ToolLinks(_) => Some(Job::ToolLinks { verify: false }),
                            Report::Review(rev) => Some(Job::Show(rev.plan_id.clone())),
                            _ => None,
                        },
                        _ => None,
                    };
                }
                _ => {}
            }
        }
        let wide = ui.available_width() >= 860. && ui.available_height() >= 560.;
        if wide {
            Panel::left("navigation")
                .exact_size(216.)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(colors(ui).sidebar)
                        .inner_margin(Margin::symmetric(16, 24)),
                )
                .show(ui, |ui| {
                    ui.add_enabled_ui(!busy && submit.is_none(), |ui| {
                        self.navigation(ui, true, &mut submit)
                    });
                });
        }
        CentralPanel::default()
            .frame(Frame::new().fill(colors(ui).canvas))
            .show(ui, |ui| {
                if !wide {
                    Frame::new()
                        .fill(colors(ui).sidebar)
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                brand(ui);
                                ui.label(
                                    RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                        .size(13.)
                                        .color(colors(ui).muted),
                                );
                                ui.add_enabled_ui(!busy, |ui| self.appearance.selector(ui, true));
                            });
                        });
                    Frame::new()
                        .inner_margin(Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.add_enabled_ui(!busy && submit.is_none(), |ui| {
                                ui.horizontal_wrapped(|ui| self.navigation(ui, false, &mut submit))
                            });
                        });
                }
                ScrollArea::vertical()
                    .id_salt(self.scroll_id)
                    .auto_shrink([false, false])
                    .animated(false)
                    .show(ui, |ui| {
                        let side = ((ui.available_width() - 920.) / 2.).max(
                            if ui.available_width() > 480. {
                                if wide { 40. } else { 24. }
                            } else {
                                10.
                            },
                        );
                        Frame::new()
                            .inner_margin(Margin::symmetric(
                                side.min(127.) as i8,
                                if wide { 36 } else { 10 },
                            ))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if self.appearance.unsaved {warning(ui,"Appearance changed for this session only. The local preference could not be saved.");}
                                if let Some(pending) = &self.pending {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(pending.label);
                                    });
                                    if let Some((model, progress)) = &pending.download {
                                        progress.show(ui, model);
                                    }
                                    if let Some((work, progress)) = &pending.files { progress.show_files(ui, *work); }
                                    match self.closing {
                                        Closing::Ask => {
                                            card(ui, |ui| {
                                                ui.strong("An operation is still running");
                                                ui.label(pending.label);
                                                if (!Popup::is_any_open(ui.ctx())
                                                    && ui.ctx().input(|i| {
                                                        !i.modifiers.any()
                                                            && i.key_pressed(Key::Escape)
                                                    }))
                                                    || ui.button("Keep working").clicked()
                                                {
                                                    self.closing = Closing::Open;
                                                }
                                                if let Some((_, progress)) = &pending.download {
                                                    note(ui, "Staged files and checkpoints are kept. Choose Download on the same approved review to resume. A copy already being sealed will finish.");
                                                    if ui.button("Pause at next checkpoint and close").clicked() {
                                                        progress.pause();
                                                        self.closing = Closing::Wait;
                                                    }
                                                } else {
                                                    note(ui, "Wait for this operation to finish so files are left in a consistent state.");
                                                    if ui.button("Close when finished").clicked() {
                                                        self.closing = Closing::Wait;
                                                    }
                                                }
                                            });
                                        }
                                        Closing::Wait => note(ui, "The window will close when the worker stops safely."),
                                        Closing::Open => note(ui, "Keep this window open until the operation finishes."),
                                    }
                                }
                                if let Some(error) = &self.error {
                                    warning(ui, error_advice(error));
                                    ui.collapsing("Details", |ui| { ui.add(Label::new(error).selectable(true)); if ui.button("Copy details").clicked() { ui.ctx().copy_text(error.clone()); } });
                                    if matches!(self.page, Page::Report(_)) {
                                        note(
                                            ui,
                                            "The previous result below has not been refreshed.",
                                        );
                                    }
                                }
                                if !busy && submit.is_none() {
                                    submit = self.content(ui);
                                } else if busy {
                                    ui.add_enabled_ui(false, |ui| { self.content(ui); });
                                }
                                let focused = ui.ctx().memory(|m| m.focused());
                                if focused != self.last_focused {
                                    self.last_focused = focused;
                                    if let Some(id) = focused
                                        && let Some(resp) = ui.ctx().read_response(id)
                                        && resp.layer_id == ui.layer_id()
                                        && ui.min_rect().intersects(resp.rect)
                                    {
                                        ui.scroll_to_rect_animation(
                                            resp.rect.expand(12.),
                                            None,
                                            egui::style::ScrollAnimation::none(),
                                        );
                                    }
                                }
                                ui.add_space(20.);
                            });
                    });
            });
        if let Some(job) = submit {
            self.submit(ui.ctx(), job);
        }
    }
    fn content(&mut self, ui: &mut Ui) -> Option<Job> {
        let escape = ui.is_enabled()
            && !Popup::is_any_open(ui.ctx())
            && ui.input(|i| !i.modifiers.any() && i.key_pressed(Key::Escape));
        let mut submit = None;
        let mut go = None;
        match &mut self.page {
            Page::Confirm(review, op) => {
                if escape || ui.button("Back to review").clicked() {
                    go = Some(Proceed::Back);
                }
                if !escape && details::confirm(ui, review, *op) {
                    go = Some(Proceed::Apply);
                }
            }
            Page::Reopen(plan, op) => {
                note(
                    ui,
                    "Reload the saved review to check the current decision before retrying.",
                );
                if *op == Operation::Fetch {
                    note(
                        ui,
                        "A paused download keeps its checkpoints. Pausing here does not revoke approval for scheduled jobs.",
                    );
                }
                if escape || ui.button("Reload review").clicked() {
                    submit = Some(Job::Show(plan.clone()));
                }
            }
            Page::Disk(_) if escape => submit = Some(Job::Open),
            Page::Disk(id) => pages::disk(ui, id, &mut self.forms, &mut submit),
            Page::Backup(_) if escape => submit = Some(Job::Open),
            Page::Backup(id) => pages::backup(ui, id, &mut self.forms.backup, &mut submit),
            Page::Local(review) => {
                if escape || ui.button("Back to review").clicked() {
                    go = Some(Proceed::ReturnLocal);
                }
                if !escape && local::start(ui, review, &mut self.forms.local) {
                    go = Some(Proceed::CheckLocal);
                }
            }
            Page::RetryLocal(plan) => {
                if escape || ui.button("Reload review and edit folder").clicked() {
                    submit = Some(Job::Show(plan.clone()));
                }
            }
            Page::Tools if escape => submit = Some(Job::Open),
            Page::Tools => tools::form(ui, &mut self.forms.tools, &mut submit),
            Page::Restore(_) if escape => submit = Some(Job::Open),
            Page::Restore(input) => restore::form(ui, input, &mut submit),
            Page::Start => self.start(ui, &mut submit),
            Page::Add => self.add(ui, &mut submit),
            Page::Report(report)
                if escape && matches!(report.as_ref(), Report::ToolRestore(r) if !r.restored) =>
            {
                submit = Some(Job::Open)
            }
            Page::Report(report)
                if escape && matches!(report.as_ref(), Report::Tools(r) if !r.saved) =>
            {
                go = Some(Proceed::Tools)
            }
            Page::Report(report)
                if escape
                    && matches!(
                        report.as_ref(),
                        Report::Preview(_) | Report::Discovery(_) | Report::NewsInbox(_)
                    ) =>
            {
                go = Some(Proceed::Add)
            }
            Page::Report(report) if escape && matches!(report.as_ref(), Report::Local(_)) => {
                go = Some(Proceed::Local)
            }
            Page::Report(report)
                if escape
                    && (matches!(report.as_ref(), Report::Setup(plan) if plan.vault_id.is_none())
                        || matches!(report.as_ref(), Report::Recovery(_))) =>
            {
                go = Some(Proceed::Edit)
            }
            Page::Report(report)
                if escape
                    && (matches!(
                        report.as_ref(),
                        Report::Volume(plan) if plan.status == "volume_preview"
                    ) || matches!(
                        report.as_ref(),
                        Report::ReplicaOptions(_)
                            | Report::Retention(_)
                            | Report::ToolLinks(_)
                            | Report::Verified(_)
                            | Report::Inspection(_)
                            | Report::Runner(_)
                            | Report::SignatureVerified(_)
                    )) =>
            {
                submit = Some(Job::Open)
            }
            Page::Report(report)
                if escape
                    && matches!(
                        report.as_ref(),
                        Report::DesktopUpdate(_) | Report::Locator(_) | Report::LocatorIndex(_)
                    ) =>
            {
                submit = Some(Job::Settings)
            }
            Page::Report(report) => report_page(ui, report, &mut submit, &mut go, &mut self.forms),
        }
        if let Some(next) = go {
            match next {
                Proceed::Local => {
                    if let Page::Report(report) = std::mem::take(&mut self.page) {
                        let review = match *report {
                            Report::Review(review) => {
                                self.forms.local.clear();
                                review
                            }
                            Report::Local(check) => check.into_reviewed(),
                            _ => unreachable!(),
                        };
                        self.navigate(Page::Local(review));
                    }
                }
                Proceed::ReturnLocal | Proceed::CheckLocal => {
                    if let Page::Local(review) = std::mem::take(&mut self.page) {
                        if matches!(next, Proceed::ReturnLocal) {
                            self.navigate(Page::Report(Box::new(Report::Review(review))));
                        } else {
                            self.navigate(Page::RetryLocal(review.plan_id.clone()));
                            submit = Some(Job::CheckLocal(review, self.forms.local.trim().into()));
                        }
                    }
                }
                Proceed::CopyLocal => {
                    if let Page::Report(report) = std::mem::take(&mut self.page)
                        && let Report::Local(check) = *report
                    {
                        self.navigate(Page::RetryLocal(check.reviewed.plan_id.clone()));
                        submit = Some(Job::CopyLocal(check));
                    }
                }
                Proceed::Confirm(op) => {
                    if let Page::Report(report) = std::mem::take(&mut self.page)
                        && let Report::Review(p) = *report
                    {
                        self.navigate(Page::Confirm(p, op));
                    }
                }
                Proceed::Apply | Proceed::Back => {
                    if let Page::Confirm(p, op) = std::mem::take(&mut self.page) {
                        if matches!(next, Proceed::Back) {
                            self.navigate(Page::Report(Box::new(Report::Review(p))));
                        } else {
                            self.navigate(Page::Reopen(p.plan_id.clone(), op));
                            submit = Some(Job::Act(p, op));
                        }
                    }
                }
                Proceed::Tools => self.navigate(Page::Tools),
                Proceed::Restore(input) => self.navigate(Page::Restore(input)),
                Proceed::Disk(id) => self.navigate(Page::Disk(id)),
                Proceed::Register => {
                    if let Page::Report(report) = std::mem::take(&mut self.page)
                        && let Report::Volume(plan) = *report
                    {
                        self.navigate(Page::Disk(plan.vault_id.clone()));
                        submit = Some(Job::Register(plan));
                    }
                }
                Proceed::Backup(id) => self.navigate(Page::Backup(id)),
                Proceed::Add => self.navigate(Page::Add),
                Proceed::Edit => self.navigate(Page::Start),
                Proceed::Create | Proceed::Review | Proceed::Recover => {
                    if let Page::Report(report) = std::mem::take(&mut self.page) {
                        match *report {
                            Report::Recovery(preview) => {
                                self.navigate(Page::Start);
                                submit = Some(Job::Recover(preview));
                            }
                            Report::Setup(plan) => {
                                self.navigate(Page::Start);
                                submit = Some(Job::Create(Box::new(plan)));
                            }
                            Report::Preview(intent) => {
                                self.navigate(Page::Add);
                                submit = Some(Job::Review(intent));
                            }
                            _ => unreachable!(),
                        }
                    }
                }
            }
        }

        submit
    }
}

fn report_page(
    ui: &mut Ui,
    report: &Report,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
    forms: &mut Forms,
) {
    match report {
        Report::Setup(plan) => {
            if plan.vault_id.is_some() {
                title(ui, "Vault created");
                note(ui, "No downloads or scheduled checks were started.");
                if action(ui, "Open library") {
                    *submit = Some(Job::Open);
                }
            } else {
                title(ui, "Check your storage plan");
                note(ui, "Preview only. No files have been written.");
            }
            card(ui, |ui| {
                row(ui, "Models", &plan.models.display().to_string());
                if let Some(path) = &plan.backup_root {
                    row(ui, "Backup volume", &path.display().to_string());
                    if plan.shared_filesystem {
                        warning(
                            ui,
                            "Both folders share a filesystem. A disk failure could lose both copies.",
                        );
                    }
                    note(
                        ui,
                        "Keep both disks mounted through setup. Copy models to the registered folder from Library.",
                    );
                }
                row(ui, "Downloads", &plan.staging.display().to_string());
                row(ui, "Catalog", &plan.catalog.display().to_string());
                row(ui, "Configuration", &plan.config.display().to_string());
                ui.separator();
                row(ui, "Free on disk", &bytes(plan.available_bytes));
                row(ui, "Keep free", &bytes(plan.reserve_bytes));
                row(ui, "Storage limit", &bytes(plan.budget_bytes));
                row(
                    ui,
                    "Spare at storage limit",
                    &bytes(plan.spare_after_limit_bytes),
                );
                if plan.spare_after_limit_bytes < plan.budget_bytes {
                    warning(
                        ui,
                        "A large download can need a second copy while it is being checked. Consider a smaller limit to leave more space for downloads.",
                    );
                }
                row(ui, "Weekly limit", &bytes(plan.weekly_limit_bytes));
                row(ui, "Network route", plan.network_route);
            });
            if plan.vault_id.is_none() {
                note(
                    ui,
                    "The limit covers preserved files. Downloads need additional temporary space.",
                );
                ui.horizontal_wrapped(|ui| {
                    if action(ui, "Create empty vault") {
                        *go = Some(Proceed::Create);
                    }
                    if ui.button("Edit settings").clicked() {
                        *go = Some(Proceed::Edit);
                    }
                });
            }
        }
        Report::Recovery(preview) => recovery::confirm(
            ui,
            preview,
            &mut forms.snapshot,
            &mut forms.snapshot_sha256,
            submit,
            go,
        ),
        Report::Rebuilt(report) => recovery::result(ui, report, submit, go),
        Report::CatalogRestored(report) => recovery::restored(ui, report, submit, go),
        Report::Volume(plan) => pages::registration(ui, plan, submit, go),
        Report::Backup(receipt) => {
            title(ui, "Catalog backup saved");
            note(
                ui,
                "The SQLite integrity check passed. Save this checksum separately so you can check the file before restoring it.",
            );
            card(ui, |ui| {
                row(ui, "Vault", &receipt.vault_id);
                row(ui, "File", &receipt.output.display().to_string());
                row(ui, "Size", &bytes(receipt.size_bytes));
                row(ui, "SHA-256", &receipt.sha256);
                if ui.button("Copy checksum").clicked() {
                    ui.ctx().copy_text(receipt.sha256.clone());
                }
            });
            note(
                ui,
                "Keep your configuration and a verified copy of each model separately. This file contains only the catalog.",
            );
            if action(ui, "Return to library") {
                *submit = Some(Job::Open);
            }
        }
        Report::Settings(settings) => {
            preferences::show(ui, settings, submit);
            preferences::language_section(
                ui,
                &mut forms.language_override,
                &mut forms.language_unsaved,
            );
            preferences::guide_section(ui, &mut forms.update_preview, submit);
            ui.add_space(6.);
            ui.collapsing("Verify offline recovery locator", |ui| {
                card(ui, |ui| {
                    let active =
                        modelprepper::i18n::resolve_from_env(forms.language_override.as_deref())
                            .locale;
                    note(
                        ui,
                        modelprepper::i18n::lookup(
                            active,
                            modelprepper::i18n::MessageKey::RecoveryOfflineOnly,
                        )
                        .text,
                    );
                    note(
                        ui,
                        "Inspects a local recovery locator JSON manifest completely offline. Never contacts mirrors, never trusts witness signatures as publisher provenance, and never authorizes downloads.",
                    );
                    path_input(
                        ui,
                        if forms.locator_is_index {
                            "Recovery index JSON file"
                        } else {
                            "Manifest JSON file"
                        },
                        &mut forms.locator_manifest_path,
                        if forms.locator_is_index {
                            "Full path to locator-index.json"
                        } else {
                            "Full path to locator-manifest.json"
                        },
                        Pick::LocatorManifest,
                    );
                    ui.checkbox(
                        &mut forms.locator_is_index,
                        "Inspect multi-locator recovery index (--index)",
                    );
                    input(ui, "Saved review plan ID (optional)", &mut forms.locator_plan, "Leave blank to inspect without a review");
                    let plan = forms.locator_plan.trim();
                    let valid = plan.is_empty() || modelprepper::validation::validate_hex(plan, 64).is_ok();
                    if !valid { warning(ui, "Copy the full plan ID from Plan and disk identifiers in Reviews."); }
                    let trimmed = forms.locator_manifest_path.trim();
                    let abs = !trimmed.is_empty() && std::path::Path::new(trimmed).is_absolute();
                    if !trimmed.is_empty() && !abs {
                        warning(ui, "Enter a full path or choose a file with Browse.");
                    }
                    let btn_label = if forms.locator_is_index {
                        "Verify locator index offline"
                    } else {
                        "Verify locator offline"
                    };
                    if ui
                        .add_enabled(abs && valid, Button::new(btn_label))
                        .clicked()
                    {
                        if forms.locator_is_index {
                            *submit = Some(Job::VerifyLocatorIndex {
                                index: std::path::PathBuf::from(trimmed),
                                plan: (!plan.is_empty()).then(|| plan.to_owned()),
                            });
                        } else {
                            *submit = Some(Job::VerifyLocator {
                                manifest: std::path::PathBuf::from(trimmed),
                                plan: (!plan.is_empty()).then(|| plan.to_owned()),
                            });
                        }
                    }
                });
            });
        }
        Report::Events(status) => pages::events(ui, status, submit),
        Report::Library(status) => library(ui, status, submit, go, &mut forms.filter),
        Report::Preview(intent) => {
            title(ui, "Check your request");
            note(
                ui,
                "Offline preview. Availability, file sizes and license are still unknown.",
            );
            card(ui, |ui| {
                row(ui, "Hugging Face", &intent.repo_id);
                row(ui, "Requested version", &intent.requested_revision);
                row(ui, "File profile", &intent.profile);
                for path in &intent.select {
                    row(ui, "Requested file", path);
                }
                row(ui, "Network route", intent.network_route);
                row(ui, "Destination", &intent.destination.display().to_string());
                row(ui, "Downloads", &intent.staging.display().to_string());
                row(ui, "Free on disk", &bytes(intent.available_bytes));
                row(ui, "Keep free", &bytes(intent.reserve_bytes));
                row(ui, "Storage limit", &bytes(intent.storage_limit_bytes));
            });
            if intent.network_route == "blocked" {
                warning(
                    ui,
                    "Check your proxy settings before contacting the publisher.",
                );
            } else {
                note(
                    ui,
                    "A review contacts Hugging Face for metadata and terms and saves the result here. It never approves a transfer or downloads weights.",
                );
                if action(ui, "Contact Hugging Face and save review") {
                    *go = Some(Proceed::Review);
                }
            }
            if ui.button("Edit request").clicked() {
                *go = Some(Proceed::Add);
            }
        }
        Report::List(page) => {
            title(ui, "Saved reviews");
            note(
                ui,
                "Recorded decisions can outlast transfer permissions. Open a review to inspect its exact files.",
            );
            if page.proposals.is_empty() {
                note(ui, "No saved reviews here yet. Start with Add model.");
                if ui.button("Add a model").clicked() {
                    *go = Some(Proceed::Add);
                }
            }
            for item in &page.proposals {
                ui.push_id(&item.plan_id, |ui| {
                    card(ui, |ui| {
                        ui.strong(&item.repo_id);
                        row(ui, "Revision", &item.resolved_revision);
                        row(ui, "Plan", &item.plan_id);
                        row(ui, "Selected files", &bytes(item.payload_bytes));
                        row(ui, "Decision", details::decision_label(item.decision));
                        let inspect_btn = ui.button("Inspect review");
                        inspect_btn.widget_info(|| {
                            WidgetInfo::labeled(
                                Role::Button,
                                ui.is_enabled(),
                                format!("Inspect review: {}", item.repo_id),
                            )
                        });
                        if inspect_btn.clicked() {
                            *submit = Some(Job::Show(item.plan_id.clone()));
                        }
                    })
                });
            }
            if let Some(next) = &page.next_after
                && ui.button("Next reviews").clicked()
            {
                *submit = Some(Job::List(Some(next.clone())));
            }
        }
        Report::Review(p) => {
            if p.check_local_hold().is_none() && ui.button("Check a local folder").clicked() {
                *go = Some(Proceed::Local);
            }
            details::review(ui, p);
            if let Some(op) = details::controls(ui, p) {
                *go = Some(Proceed::Confirm(op));
            }
        }
        Report::Local(check) => {
            if ui.button("Edit folder").clicked() {
                *go = Some(Proceed::Local);
            }
            if local::confirm(ui, check) {
                *go = Some(Proceed::CopyLocal);
            }
        }
        Report::Adopted(receipt) => {
            local::receipt(ui, receipt);
            if action(ui, "View library") {
                *submit = Some(Job::Open);
            }
        }
        Report::ReplicaOptions(options) => replica::choose(ui, options, submit),
        Report::Replica(receipt) => replica::receipt(ui, receipt, submit),
        Report::Sealed(seal) => {
            title(ui, "Copy preserved");
            card(ui, |ui| {
                ui.strong(&seal.repo_id);
                row(ui, "Commit", &seal.resolved_revision);
                row(ui, "Files", &seal.file_count.to_string());
                row(ui, "Payload", &bytes(seal.size_bytes));
                row(ui, "Location", &seal.path.display().to_string());
                row(ui, "Plan", &seal.plan_id);
            });
            note(
                ui,
                "The files match the publisher. Offline use still needs a runtime and a successful task.",
            );
            if action(ui, "View library") {
                *submit = Some(Job::Open);
            }
        }
        Report::Verified(v) => details::verified(ui, v, submit, go),
        Report::Retention(report) => {
            section(ui, "RETENTION DRY RUN");
            title(ui, "Protected stash and retention preview");
            note(ui, &report.guidance);
            card(ui, |ui| {
                row(ui, "Mode", report.policy.mode.as_str());
                row(
                    ui,
                    "Keep revisions",
                    &report.policy.keep_revisions.to_string(),
                );
                row(
                    ui,
                    "Protected stash",
                    &format!(
                        "{} copy(ies)  /  {} of {} cap",
                        report.stash_count,
                        bytes(report.stash_bytes),
                        bytes(report.policy.stash_cap_bytes)
                    ),
                );
                row(
                    ui,
                    "Regular pool",
                    &format!(
                        "{} copy(ies)  /  {} ({} candidate(s), {} reclaimable)",
                        report.regular_count,
                        bytes(report.regular_bytes),
                        report.candidate_count,
                        bytes(report.reclaimable_bytes)
                    ),
                );
                if report.stash_over_cap {
                    warning(
                        ui,
                        "Protected stash exceeds the configured cap. Stashed copies stay protected; nothing was removed.",
                    );
                }
                if report.entries.is_empty() {
                    note(ui, "No preserved copies recorded yet.");
                } else {
                    details::pages(ui, "Evaluated copies", &report.entries, |ui, entry| {
                        ui.separator();
                        let rev: String = entry.resolved_revision.chars().take(12).collect();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(&entry.repo_id)
                                    .family(emphasis())
                                    .strong()
                                    .color(colors(ui).ink),
                            );
                            note(ui, &format!("{rev}  /  {}", entry.pool));
                            if let Some(sz) = entry.measured_bytes {
                                note(ui, &bytes(sz));
                            }
                        });
                        let status_label = if entry.candidate_for_removal {
                            "Candidate (requires live upstream re-check)"
                        } else {
                            "Kept"
                        };
                        let detail = if entry.keep_reasons.is_empty() {
                            status_label.to_owned()
                        } else {
                            format!("{status_label}  /  {}", entry.keep_reasons.join(", "))
                        };
                        note(ui, &detail);
                    });
                }
                if ui.button("Back to library").clicked() {
                    *submit = Some(Job::Open);
                }
            });
        }
        Report::ToolLinks(view) => {
            let report = &view.report;
            section(ui, "LINKED TOOLS");
            title(ui, "Model and tool archive links");
            note(
                ui,
                "Saved links, disk verification, and offline runtime tests stay strictly separate.",
            );
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if action(ui, "Verify on disk") {
                        *submit = Some(Job::ToolLinks { verify: true });
                    }
                    if ui.button("Back to library").clicked() {
                        *submit = Some(Job::Open);
                    }
                });
                if !view.models.is_empty() && !view.tools.is_empty() {
                    ui.separator();
                    ui.collapsing("Link a model to a saved tool set", |ui| {
                        let model_selected = view
                            .models
                            .iter()
                            .find(|(id, _)| id == &forms.link_model_plan)
                            .map(|(_, l)| l.as_str());
                        let model_label = model_selected.unwrap_or("Select preserved model");
                        eframe::egui::ComboBox::from_id_salt("link_model_picker")
                            .width(ui.available_width().min(260.))
                            .selected_text(model_label)
                            .show_ui(ui, |ui| {
                                for (id, label) in &view.models {
                                    ui.selectable_value(
                                        &mut forms.link_model_plan,
                                        id.clone(),
                                        label,
                                    );
                                }
                            });
                        let tool_selected = view
                            .tools
                            .iter()
                            .find(|(id, _)| id == &forms.link_tool_plan)
                            .map(|(_, l)| l.as_str());
                        let tool_label = tool_selected.unwrap_or("Select saved tool set");
                        eframe::egui::ComboBox::from_id_salt("link_tool_picker")
                            .width(ui.available_width().min(260.))
                            .selected_text(tool_label)
                            .show_ui(ui, |ui| {
                                for (id, label) in &view.tools {
                                    ui.selectable_value(
                                        &mut forms.link_tool_plan,
                                        id.clone(),
                                        label,
                                    );
                                }
                            });
                        input(
                            ui,
                            "Note (optional)",
                            &mut forms.link_note,
                            "For example: llama.cpp CPU runtime",
                        );
                        let can_link = model_selected.is_some() && tool_selected.is_some();
                        if ui
                            .add_enabled(can_link, Button::new("Record link"))
                            .clicked()
                        {
                            let note_val = (!forms.link_note.trim().is_empty())
                                .then(|| forms.link_note.trim().to_owned());
                            *submit = Some(Job::LinkTools {
                                model_plan_id: forms.link_model_plan.clone(),
                                tool_plan_id: forms.link_tool_plan.clone(),
                                note: note_val,
                            });
                        }
                    });
                }
                if report.links.is_empty() {
                    ui.separator();
                    note(
                        ui,
                        "No model plans are linked to tool archives yet. Save a tool set first, then choose the saved model and tool set here.",
                    );
                } else {
                    details::pages(ui, "Linked sets", &report.links, |ui, link| {
                        ui.separator();
                        ui.strong(format!(
                            "{}  ->  {}",
                            link.model.repo_id, link.tools.repo_id
                        ));
                        note(
                            ui,
                            &format!(
                                "Saved  /  Model verification: {}  /  Tool verification: {}  /  Tested: {}",
                                link.model.verification, link.tools.verification, link.tested
                            ),
                        );
                        if !link.note.is_empty() {
                            note(ui, &format!("Note: {}", link.note));
                        }
                    });
                }
            });
        }
        Report::Discovery(snap) => {
            section(ui, "BOUNDED DISCOVERY");
            title(ui, "Hugging Face discovery snapshot");
            note(ui, &snap.guidance);
            card(ui, |ui| {
                row(
                    ui,
                    "Scan",
                    &format!(
                        "{}  ({} candidate(s), {} page(s))",
                        if snap.partial { "Partial" } else { "Complete" },
                        snap.candidates.len(),
                        snap.pages_fetched
                    ),
                );
                if let Some(reason) = &snap.interrupted_reason {
                    warning(ui, reason);
                }
                if snap.candidates.is_empty() {
                    note(ui, "No matching models returned for this query.");
                } else {
                    let mut picked: Option<String> = None;
                    details::pages(ui, "Candidates", &snap.candidates, |ui, cand| {
                        ui.separator();
                        ui.push_id(cand.position, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(&cand.repo_id)
                                        .family(emphasis())
                                        .strong()
                                        .color(colors(ui).ink),
                                );
                                if let Some(tag) = &cand.pipeline_tag {
                                    note(ui, tag);
                                }
                                if cand.gated {
                                    warning(ui, "Gated");
                                }
                                let use_btn = ui
                                    .button("Use")
                                    .on_hover_text(format!("Prefill {}", cand.repo_id));
                                use_btn.widget_info(|| {
                                    WidgetInfo::labeled(
                                        Role::Button,
                                        ui.is_enabled(),
                                        format!("Use: {}", cand.repo_id),
                                    )
                                });
                                if use_btn.clicked() {
                                    picked = Some(cand.repo_id.clone());
                                }
                            });
                        });
                    });
                    if let Some(repo) = picked {
                        forms.source = repo;
                        forms.revision = "main".into();
                        forms.select.clear();
                        *go = Some(Proceed::Add);
                    }
                }
                if ui.button("Back to Add model").clicked() {
                    *go = Some(Proceed::Add);
                }
            });
        }
        Report::NewsInbox(report) => {
            section(ui, "OFFLINE MODEL NEWS INBOX");
            title(ui, "Local model news feed review");
            note(ui, report.guidance);
            card(ui, |ui| {
                row(
                    ui,
                    "Summary",
                    &format!(
                        "{} item(s)  /  {} feed(s)  /  {} stale  /  {} deceptive link(s)",
                        report.items.len(),
                        report.feeds.len(),
                        report.stale_item_count,
                        report.deceptive_link_count
                    ),
                );
                if report.unavailable_feed_count > 0 {
                    for feed in report.feeds.iter().filter(|f| f.retrieval_outcome != "ok") {
                        let detail = feed
                            .detail
                            .as_deref()
                            .unwrap_or("unreadable or invalid feed");
                        warning(
                            ui,
                            &format!("Feed {} ({}): {detail}", feed.label, feed.retrieval_outcome),
                        );
                    }
                }
                for conflict in &report.contradictions {
                    warning(
                        ui,
                        &format!(
                            "Conflicting claims for {}: {}",
                            conflict.subject, conflict.note
                        ),
                    );
                }
                if report.items.is_empty() {
                    note(ui, "No news items were parsed from the selected feed.");
                } else {
                    details::pages(ui, "Headlines", &report.items, |ui, item| {
                        ui.separator();
                        ui.strong(&item.title);
                        let date = item.published_date.as_deref().unwrap_or("date unknown");
                        let source = item
                            .citations
                            .first()
                            .map(|c| c.source.as_str())
                            .unwrap_or("local feed");
                        let kind = match item.source_kind {
                            modelprepper::news::NewsSourceKind::PublisherAnnouncement => {
                                "publisher announcement"
                            }
                            modelprepper::news::NewsSourceKind::ReleaseFiles => "release files",
                            modelprepper::news::NewsSourceKind::IndependentReporting => {
                                "independent reporting"
                            }
                        };
                        note(ui, &format!("{source}  /  {kind}  /  {date}"));
                        if item.contradictory {
                            warning(
                                ui,
                                "Conflicting claims appear for this story; verify directly with a fresh publisher review.",
                            );
                        }
                        if item.deceptive_link {
                            let reasons = if item.link_warnings.is_empty() {
                                "non-standard link".to_owned()
                            } else {
                                item.link_warnings.join(", ")
                            };
                            warning(
                                ui,
                                &format!(
                                    "Deceptive link warning ({reasons}). Inspect before opening."
                                ),
                            );
                        }
                        if item.stale {
                            note(ui, "Older than stale window.");
                        }
                        note(ui, &item.link);
                    });
                }
                if ui.button("Back to Add model").clicked() {
                    *go = Some(Proceed::Add);
                }
            });
        }
        Report::Locator(report) => {
            section(ui, "OFFLINE RECOVERY LOCATOR");
            title(ui, "Recovery locator qualification");
            note(ui, report.scope_note());
            card(ui, |ui| {
                row(ui, "Coverage", &report.coverage.replace('_', " "));
                row(ui, "Source", &report.source_id);
                row(
                    ui,
                    "Manifest repo",
                    &format!("{} ({})", report.manifest_repo_id, report.manifest_revision),
                );
                row(ui, "Representation", &report.manifest_representation);
                row(ui, "Manifest SHA-256", &report.manifest_sha256);
                row(ui, "Witness signature", report.signature_label());
                for blocker in &report.blockers {
                    warning(ui, &blocker.replace('_', " "));
                }
                if !report.files.is_empty() {
                    details::pages(ui, "Declared files", &report.files, |ui, f| {
                        ui.separator();
                        ui.strong(&f.path);
                        note(ui, &format!("Status: {}", f.status));
                    });
                }
                if ui.button("Back to Settings").clicked() {
                    *submit = Some(Job::Settings);
                }
            });
        }
        Report::LocatorIndex(idx) => {
            section(ui, "OFFLINE RECOVERY INDEX");
            title(ui, "Multi-locator recovery index");
            note(ui, &idx.guidance);
            card(ui, |ui| {
                row(
                    ui,
                    "Nominal locators",
                    &idx.nominal_locator_count.to_string(),
                );
                row(
                    ui,
                    "Complete matches",
                    &idx.complete_match_count.to_string(),
                );
                row(
                    ui,
                    "Independent origins",
                    &idx.independent_origin_count.to_string(),
                );
                row(ui, "Index SHA-256", &idx.index_sha256);
                if idx.false_redundancy {
                    warning(
                        ui,
                        "False redundancy detected: multiple complete matches share an upstream origin.",
                    );
                    for group in &idx.shared_origins {
                        warning(
                            ui,
                            &format!("Shared origin {} ({} entries)", group.origin, group.count),
                        );
                    }
                }
                if !idx.entries.is_empty() {
                    details::pages(ui, "Locator entries", &idx.entries, |ui, entry| {
                        ui.separator();
                        ui.strong(format!("{} ({})", entry.manifest_repo_id, entry.source_id));
                        row(ui, "Coverage", &entry.coverage.replace('_', " "));
                        row(ui, "Manifest SHA-256", &entry.manifest_sha256);
                        row(ui, "Witness signature", entry.signature_label());
                    });
                }
                if ui.button("Back to Settings").clicked() {
                    *submit = Some(Job::Settings);
                }
            });
        }
        Report::Runner(handoff) => {
            section(ui, "RUNNER HAND-OFF");
            title(ui, "Run offline commands");
            note(
                ui,
                "Prepared for runner only. ModelPrepper did not execute a runtime, verify payload bytes, or modify the vault.",
            );
            card(ui, |ui| {
                row(ui, "Model", &handoff.repo_id);
                row(ui, "Target", handoff.target);
                row(ui, "Revision", &handoff.resolved_revision);
                row(ui, "Plan", &handoff.plan_id);
                row(ui, "Offline task", handoff.offline_task);
                ui.horizontal_wrapped(|ui| {
                    for (t, label) in [
                        (modelprepper::runner::RunnerTarget::LlamaCpp, "llama.cpp"),
                        (modelprepper::runner::RunnerTarget::Ollama, "Ollama"),
                        (modelprepper::runner::RunnerTarget::LmStudio, "LM Studio"),
                        (modelprepper::runner::RunnerTarget::Jan, "Jan"),
                        (modelprepper::runner::RunnerTarget::Vllm, "vLLM"),
                    ] {
                        let active = handoff.target == t.as_str();
                        if ui.selectable_label(active, label).clicked() {
                            *submit = Some(Job::RunnerHandoff {
                                plan: handoff.plan_id.clone(),
                                target: t,
                            });
                        }
                    }
                });
                for w in &handoff.warnings {
                    warning(ui, w);
                }
                ui.separator();
                ui.strong("Commands");
                for (i, cmd) in handoff.commands.iter().enumerate() {
                    ui.push_id(("runner_cmd", i), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(Label::new(RichText::new(cmd).monospace()).selectable(true));
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(cmd.clone());
                            }
                        });
                    });
                }
                ui.separator();
                note(ui, "Read-only view export:");
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        Label::new(RichText::new(&handoff.view_export_command).monospace())
                            .selectable(true),
                    );
                    if ui.button("Copy view-export").clicked() {
                        ui.ctx().copy_text(handoff.view_export_command.clone());
                    }
                });
                note(ui, &format!("Readiness check: {}", handoff.readiness_hint));
                if ui.button("Back to library").clicked() {
                    *submit = Some(Job::Open);
                }
            });
        }
        Report::SignatureVerified(sig) => {
            section(ui, "OWNER SIGNATURE VERIFICATION");
            title(ui, "Owner signature verified");
            note(
                ui,
                "Owner signatures attest to bundle custody manifest authorship only. They do not verify licenses, establish runtime readiness, or authorize transfers.",
            );
            card(ui, |ui| {
                ui.label(RichText::new("Verified").strong().color(colors(ui).good));
                row(ui, "Algorithm", &sig.algorithm);
                row(ui, "Key ID", &sig.key_id);
                row(
                    ui,
                    "Post-quantum verified",
                    if sig.post_quantum_verified {
                        "Yes"
                    } else {
                        "No (classical only)"
                    },
                );
                row(ui, "Policy", sig.policy);
                row(
                    ui,
                    "Historical chain",
                    &format!(
                        "{} of {} verified",
                        sig.historical_verified_count, sig.historical_count
                    ),
                );
                row(
                    ui,
                    "Trust anchor matched",
                    match sig.trust_anchor_matched {
                        Some(true) => "Yes",
                        Some(false) => "No",
                        None => "Not supplied",
                    },
                );
                row(ui, "Bundle SHA-256", &sig.bundle_sha256);
                row(ui, "Signed at (Unix)", &sig.signed_at_unix.to_string());
                if ui.button("Back to library").clicked() {
                    *submit = Some(Job::Open);
                }
            });
        }
        Report::Inspection(report) => {
            inspection::show(ui, report);
            if ui.button("Back to library").clicked() {
                *submit = Some(Job::Open);
            }
        }
        Report::Tools(report) => tools::show(ui, report, submit, go),
        Report::ToolRestore(report) => restore::show(ui, report, submit, go),
        Report::DesktopUpdate(report) => preferences::update_result(
            ui,
            report,
            forms.update_preview,
            &mut forms.update_folder,
            submit,
        ),
    }
}

enum Proceed {
    Tools,
    Restore(restore::Input),
    Disk(String),
    Register,
    Recover,
    Local,
    CheckLocal,
    ReturnLocal,
    CopyLocal,
    Backup(String),
    Confirm(Operation),
    Apply,
    Back,
    Create,
    Edit,
    Review,
    Add,
}

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        if self.smoke {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests;
