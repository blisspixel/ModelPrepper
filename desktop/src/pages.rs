use super::*;

impl Desktop {
    pub(super) fn start(&mut self, ui: &mut Ui, submit: &mut Option<Job>) {
        banner(ui);
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(!self.opening, "New vault").clicked() {
                self.opening = false;
                self.error = None;
            }
            if ui.selectable_label(self.opening, "Open existing").clicked() {
                self.opening = true;
                self.error = None;
            }
        });
        let f = &mut self.forms;
        card(ui, |ui| {
            if self.opening {
                ui.heading("Open a local vault");
                input(
                    ui,
                    "Configuration file",
                    &mut f.config,
                    "Full path to config.toml",
                );
                warning(
                    ui,
                    "Opening an older catalog can upgrade it to schema 9. Back it up with your previous version first.",
                );
                note(
                    ui,
                    "Open only configurations you trust. Opening reads the catalog and checks which disks are connected.",
                );
                if action(ui, "Open library") {
                    *submit = Some(Job::Open);
                }
                ui.collapsing("Missing catalog?", |ui| {
                    note(ui,"If you have a private catalog snapshot, restore it first to keep reviews and history. Otherwise inspect the disks listed in this configuration.");
                    if ui.button("Preview recovery").clicked() {
                        *submit = Some(Job::PreviewRecovery);
                    }
                });
            } else {
                ui.heading("Choose your storage");
                input(
                    ui,
                    "Vault folder",
                    &mut f.root,
                    "Default: ModelPrepper in your home folder",
                );
                note(
                    ui,
                    "Use a new or empty folder. Leave it blank to use the default.",
                );
                if ui.available_width() > 520. {
                    ui.columns(2, |cols| {
                        input(
                            &mut cols[0],
                            "Storage limit",
                            &mut f.budget,
                            "Suggest a limit",
                        );
                        input(&mut cols[1], "Space to keep free", &mut f.reserve, "20GB");
                    });
                } else {
                    input(ui, "Storage limit", &mut f.budget, "Suggest a limit");
                    input(ui, "Space to keep free", &mut f.reserve, "20GB");
                }
                note(
                    ui,
                    "Use sizes like 400GB or 1.5TB. You can review the limit before creating the vault.",
                );
                ui.collapsing("Second disk (optional)", |ui| {
                    input(ui,"Backup folder",&mut f.backup_root,"Full path to an existing empty folder");
                    note(ui,"Choose a folder on a separate disk outside the vault. Two folders on one disk can fail together. You can copy individual models after setup.");
                });
                ui.collapsing("Configuration file", |ui| {
                    input(
                        ui,
                        "Save outside the vault",
                        &mut f.config,
                        "Full path to config.toml",
                    );
                });
                ui.add_space(4.);
                if action(ui, "Preview storage") {
                    *submit = Some(Job::PreviewSetup {
                        root: f.root.clone(),
                        backup_root: f.backup_root.clone(),
                        budget: f.budget.clone(),
                        reserve: f.reserve.clone(),
                    });
                }
            }
        });
    }

    pub(super) fn add(&mut self, ui: &mut Ui, submit: &mut Option<Job>) {
        title(ui, "Add a model");
        note(
            ui,
            "Preview the destination offline. You decide when to contact the publisher.",
        );
        let f = &mut self.forms;
        card(ui, |ui| {
            input(
                ui,
                "Hugging Face model name or link",
                &mut f.source,
                "owner/model or https://huggingface.co/owner/model",
            );
            input(ui, "Branch, tag or commit", &mut f.revision, "main");
            input(
                ui,
                "GGUF file (optional)",
                &mut f.select,
                "Relative path, such as folder/model.gguf",
            );
            note(
                ui,
                "Leave the filename blank to use the vault's file profile.",
            );
            if action(ui, "Preview offline") {
                *submit = Some(Job::Preview {
                    source: f.source.trim().into(),
                    revision: f.revision.trim().into(),
                    select: f.select.trim().into(),
                });
            }
        });
    }
}

pub(super) fn library(
    ui: &mut Ui,
    status: &vault::Status,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    title(ui, "Your library");
    note(ui, "Local snapshot. Choose Library to refresh disk status.");
    card(ui, |ui| {
        row(ui, "Vault", &status.vault_id);
        row(ui, "Network route", status.network_route);
        for volume in &status.volumes {
            ui.separator();
            ui.strong(&volume.label);
            row(ui, "Location", &volume.path.display().to_string());
            row(ui, "Disk status", volume.state);
            if volume.read_only {
                warning(ui, "This disk is read-only.");
            }
            if let Some(free) = volume.available_bytes {
                row(ui, "Free on disk", &bytes(free));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("Back up catalog").clicked() {
            *go = Some(Proceed::Backup(status.vault_id.clone()));
        }
        if ui.button("Add backup disk").clicked() {
            *go = Some(Proceed::Disk(status.vault_id.clone()));
        }
    });
    for repo in &status.unknown_upstream_history {
        warning(
            ui,
            &format!(
                "{repo}   Publisher history is incomplete after recovery. Keep these copies. Verify files separately."
            ),
        );
    }
    for event in status.upstream.iter().filter(|e| e.open) {
        warning(
            ui,
            &format!(
                "{}   {}   Last checked {}",
                event.repo_id,
                event.kind.replace('_', " "),
                event.last_seen
            ),
        );
    }
    if status.preserved.is_empty() && status.replicas.is_empty() {
        card(ui, |ui| {
            ui.heading("No models saved yet");
            note(
                ui,
                "Start with a model name or a link. Your first preview stays on this computer.",
            );
            if action(ui, "Preview a model") {
                *go = Some(Proceed::Add);
            }
        });
    } else {
        note(
            ui,
            "Catalog records only. Verify a copy to check the files on its disk.",
        );
        for (kind, copies) in [
            ("Preserved", &status.preserved),
            ("Backup", &status.replicas),
        ] {
            for copy in copies {
                ui.push_id((kind, &copy.plan_id, &copy.volume_label), |ui| {
                    card(ui, |ui| {
                        ui.heading(&copy.repo_id);
                        row(ui, kind, &copy.volume_label);
                        row(ui, "Origin", &copy.provenance);
                        row(ui, "Revision", &copy.resolved_revision);
                        row(ui, "Plan", &copy.plan_id);
                        if kind == "Preserved" {
                            replica::offer(ui, status, copy, submit);
                        }
                        if action(ui, "Verify files on this disk") {
                            *submit = Some(Job::Verify {
                                plan: copy.plan_id.clone(),
                                volume: copy.volume_label.clone(),
                            });
                        }
                    })
                });
            }
        }
    }
}

pub(super) fn backup(ui: &mut Ui, id: &str, path: &mut String, submit: &mut Option<Job>) {
    title(ui, "Back up catalog");
    note(
        ui,
        "Save the library records, reviews and approval history. Model files and the configuration need separate copies.",
    );
    card(ui, |ui| {
        row(ui, "Vault", id);
        warning(
            ui,
            "The file contains private data. Choose a private folder on another encrypted local disk. The app does not encrypt it.",
        );
        input(
            ui,
            "New backup file",
            path,
            "Full path including a filename such as catalog-01.sqlite3",
        );
        note(
            ui,
            "Use an existing folder outside the catalog, downloads and model folders. Existing files are never replaced.",
        );
        if !path.is_empty() {
            row(ui, "Save to", path);
            if action(ui, "Save catalog backup") {
                *submit = Some(Job::Backup {
                    vault_id: id.into(),
                    output: path.as_str().into(),
                });
            }
        }
    });
    if ui.button("Cancel and reload library").clicked() {
        *submit = Some(Job::Open);
    }
}

pub(super) fn disk(ui: &mut Ui, id: &str, f: &mut Forms, submit: &mut Option<Job>) {
    title(ui, "Add a backup disk");
    note(
        ui,
        "Connect a separate disk and create an empty folder on it. Back up the catalog and configuration first. Pause any scheduled jobs while setting up the disk.",
    );
    card(ui, |ui| {
        row(ui, "Vault", id);
        input(ui, "Disk name", &mut f.disk_label, "For example, offsite");
        input(
            ui,
            "Empty folder",
            &mut f.disk_folder,
            "Full path including the drive or root folder",
        );
        note(
            ui,
            "Choose a folder outside the catalog, downloads and existing model folders. No models will be copied until you choose them.",
        );
        if action(ui, "Preview backup disk") {
            *submit = Some(Job::PreviewVolume {
                vault_id: id.into(),
                label: f.disk_label.clone(),
                folder: f.disk_folder.as_str().into(),
            });
        }
    });
    if ui.button("Cancel and reload library").clicked() {
        *submit = Some(Job::Open);
    }
}

pub(super) fn registration(
    ui: &mut Ui,
    plan: &vault::VolumeRegistration,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    let preview = plan.status == "volume_preview";
    title(
        ui,
        if preview {
            "Check the backup disk"
        } else {
            "Backup disk registered"
        },
    );
    card(ui, |ui| {
        row(ui, "Vault", &plan.vault_id);
        row(ui, "Disk name", &plan.label);
        row(ui, "Folder", &plan.path.display().to_string());
        row(ui, "Configuration", &plan.config.display().to_string());
        row(ui, "Free space", &bytes(plan.available_bytes));
        row(ui, "Keep free", &bytes(plan.reserve_bytes));
        if !plan.shared_with.is_empty() {
            warning(
                ui,
                &format!(
                    "Shares a filesystem with {}. A single disk failure could lose both copies.",
                    plan.shared_with.join(", ")
                ),
            );
        }
        if plan.available_bytes <= plan.reserve_bytes {
            warning(
                ui,
                "There is no space for a model after the free-space reserve.",
            );
        }
    });
    if preview {
        note(
            ui,
            "Check that the intended disk is mounted. Registration writes a disk marker and updates this configuration and catalog. Your models and approvals stay unchanged.",
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Edit disk").clicked() {
                *go = Some(Proceed::Disk(plan.vault_id.clone()));
            }
            if action(ui, "Register backup disk") {
                *go = Some(Proceed::Register);
            }
        });
    } else {
        note(
            ui,
            "Save the updated configuration and a new private catalog backup together. To keep a second model copy, choose Check original for a second copy in Library.",
        );
        if action(ui, "View library") {
            *submit = Some(Job::Open);
        }
    }
}
