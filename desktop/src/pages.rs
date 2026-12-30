use super::*;

impl Desktop {
    pub(super) fn start(&mut self, ui: &mut Ui, submit: &mut Option<Job>) {
        welcome(ui, self.opening);
        let f = &mut self.forms;
        card(ui, |ui| {
            if self.opening {
                path_input(
                    ui,
                    "Configuration file",
                    &mut f.config,
                    "Full path to config.toml",
                    Pick::Config,
                );
                warning(
                    ui,
                    "Opening an older catalog can upgrade it to schema 12. Back it up with your previous version first.",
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
                ui.heading("Storage settings");
                path_input(
                    ui,
                    "Vault folder",
                    &mut f.root,
                    "Default: ModelPrepper in your home folder",
                    Pick::Folder,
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
                        input(
                            &mut cols[1],
                            "Space to keep free",
                            &mut f.reserve,
                            "Automatic reserve",
                        );
                    });
                } else {
                    input(ui, "Storage limit", &mut f.budget, "Suggest a limit");
                    input(
                        ui,
                        "Space to keep free",
                        &mut f.reserve,
                        "Automatic reserve",
                    );
                }
                note(
                    ui,
                    "Use sizes like 400GB or 1.5TB. You can review the limit before creating the vault.",
                );
                ui.collapsing("Second disk (optional)", |ui| {
                    path_input(ui,"Backup folder",&mut f.backup_root,"Full path to an existing empty folder",Pick::Folder);
                    note(ui,"Choose a folder on a separate disk outside the vault. Two folders on one disk can fail together. You can copy individual models after setup.");
                });
                ui.collapsing("Configuration file", |ui| {
                    path_input(
                        ui,
                        "Save outside the vault",
                        &mut f.config,
                        "Full path to config.toml",
                        Pick::SaveConfig,
                    );
                });
                ui.add_space(4.);
                if action(ui, "Preview storage") {
                    *submit = Some(Job::PreviewSetup {
                        root: f.root.trim().to_owned(),
                        backup_root: f.backup_root.trim().to_owned(),
                        budget: f.budget.trim().to_owned(),
                        reserve: f.reserve.trim().to_owned(),
                    });
                }
            }
        });
    }

    pub(super) fn add(&mut self, ui: &mut Ui, submit: &mut Option<Job>) {
        section(ui, "SOURCE");
        title(ui, "Add a model");
        let f = &mut self.forms;
        let active_locale =
            modelprepper::i18n::resolve_from_env(f.language_override.as_deref()).locale;
        note(
            ui,
            modelprepper::i18n::lookup(
                active_locale,
                modelprepper::i18n::MessageKey::ReviewNotApprovalWarning,
            )
            .text,
        );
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
            ui.add_space(6.);
            ui.collapsing("Search Hugging Face (bounded)", |ui| {
                note(
                    ui,
                    "Explicit query only (up to 20 results, 1 page). Never ranks, verifies licenses, or approves downloads.",
                );
                input(
                    ui,
                    "Keyword (optional)",
                    &mut f.discover_search,
                    "For example: qwen, llama, whisper",
                );
                input(
                    ui,
                    "Tag filter (optional)",
                    &mut f.discover_filter,
                    "For example: gguf or safetensors",
                );
                let has_term =
                    !f.discover_search.trim().is_empty() || !f.discover_filter.trim().is_empty();
                if ui
                    .add_enabled(has_term, Button::new("Search Hugging Face"))
                    .on_hover_text("Contact huggingface.co with this bounded query")
                    .clicked()
                {
                    let search = (!f.discover_search.trim().is_empty())
                        .then(|| f.discover_search.trim().to_owned());
                    let filter = (!f.discover_filter.trim().is_empty())
                        .then(|| f.discover_filter.trim().to_owned());
                    *submit = Some(Job::DiscoverHub(
                        modelprepper::hub_discovery::DiscoveryQuery {
                            search,
                            author: None,
                            filter,
                            limit: 20,
                            max_pages: 1,
                        },
                    ));
                }
                ui.separator();
                note(
                    ui,
                    "Or open a previously saved schema-1 discovery snapshot completely offline:",
                );
                path_input(
                    ui,
                    "Saved discovery snapshot",
                    &mut f.discover_snapshot_path,
                    "Full path to hub-discovery.json",
                    Pick::LocatorManifest,
                );
                let snap_trimmed = f.discover_snapshot_path.trim();
                let snap_abs =
                    !snap_trimmed.is_empty() && std::path::Path::new(snap_trimmed).is_absolute();
                if !snap_trimmed.is_empty() && !snap_abs {
                    warning(ui, "Enter a full path or choose a file with Browse.");
                }
                if ui
                    .add_enabled(snap_abs, Button::new("Open snapshot offline"))
                    .clicked()
                {
                    *submit = Some(Job::LoadDiscoverySnapshot {
                        path: std::path::PathBuf::from(snap_trimmed),
                    });
                }
            });
        });
        ui.add_space(6.);
        ui.collapsing("Read local model news feed (offline)", |ui| {
            card(ui, |ui| {
                note(
                    ui,
                    "Inspect a local RSS 2.0, Atom, or JSON Feed 1.1 file completely offline (1 MiB cap). Headlines never establish removal or authorize downloads.",
                );
                path_input(
                    ui,
                    "Local feed file",
                    &mut f.news_feed_path,
                    "Full path to model-news.json, .rss, or .atom",
                    Pick::Feed,
                );
                let trimmed = f.news_feed_path.trim();
                let abs = !trimmed.is_empty() && std::path::Path::new(trimmed).is_absolute();
                if !trimmed.is_empty() && !abs {
                    warning(ui, "Enter a full path or choose a file with Browse.");
                }
                if ui
                    .add_enabled(abs, Button::new("Read feed offline"))
                    .clicked()
                {
                    *submit = Some(Job::NewsCheck {
                        path: std::path::PathBuf::from(trimmed),
                    });
                }
            });
        });
        let starter = self
            .starter
            .get_or_insert_with(|| modelprepper::fit::starter_report(None).ok());
        if let Some(report) = starter.as_ref() {
            ui.add_space(10.);
            section(ui, "STARTER MODELS (OFFLINE FIT)");
            card(ui, |ui| {
                let ram = match report.hardware.total_memory_bytes {
                    Some(total) => format!("{} RAM detected", bytes(total)),
                    None => "RAM unknown".to_owned(),
                };
                let cpus = match report.hardware.cpu_threads {
                    Some(n) => format!("{n} CPU threads"),
                    None => "CPU threads unknown".to_owned(),
                };
                let gpu = match report.hardware.gpu_vram_bytes {
                    Some(vram) => format!("  /  {} VRAM", bytes(vram)),
                    None => String::new(),
                };
                note(
                    ui,
                    &format!(
                        "Dated {}  /  {ram}{gpu}  /  {cpus}. Pick one to prefill the form, then preview offline.",
                        report.starter_list_date
                    ),
                );
                note(ui, &report.device_summary);
                let packs = modelprepper::fit::capability_packs_with(
                    report.hardware.clone(),
                    report.network_route,
                    report.available_disk_bytes,
                    report.reserve_bytes,
                    report.remaining_storage_bytes,
                );
                if let Some(pack_id) = packs.recommended_pack_id {
                    note(
                        ui,
                        &format!(
                            "Matched offline capability tier: {pack_id} (review and approval remain manual)."
                        ),
                    );
                }
                let mut picked_repo: Option<&'static str> = None;
                for entry in &report.entries {
                    ui.separator();
                    ui.push_id(entry.id, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(entry.repo_id)
                                    .family(emphasis())
                                    .strong()
                                    .color(colors(ui).ink),
                            );
                            let (fit_label, good) = match entry.memory_fit {
                                "likely_fits" => ("Likely fits RAM", true),
                                "tight" => ("Tight RAM", false),
                                "insufficient" => ("Low RAM", false),
                                _ => ("RAM unknown", false),
                            };
                            Frame::new()
                                .inner_margin(Margin::symmetric(7, 2))
                                .corner_radius(6)
                                .fill(if good {
                                    colors(ui).good_fill
                                } else {
                                    colors(ui).caution_fill
                                })
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(fit_label)
                                            .size(12.)
                                            .family(emphasis())
                                            .color(if good {
                                                colors(ui).good
                                            } else {
                                                colors(ui).caution
                                            }),
                                    );
                                });
                            let use_btn = ui
                                .button("Use")
                                .on_hover_text(format!("Prefill {}", entry.repo_id));
                            use_btn.widget_info(|| {
                                WidgetInfo::labeled(
                                    Role::Button,
                                    ui.is_enabled(),
                                    format!("Use: {}", entry.repo_id),
                                )
                            });
                            if use_btn.clicked() {
                                picked_repo = Some(entry.repo_id);
                            }
                        });
                        let stage_label = match entry.rush_stage {
                            "first_minutes" => "First minutes",
                            "first_hours" => "First hours",
                            other => other,
                        };
                        note(
                            ui,
                            &format!(
                                "{}  /  ~{} disk, {}+ RAM  /  Offline task: {}  /  {}",
                                stage_label,
                                bytes(entry.approx_disk_bytes),
                                bytes(entry.min_ram_bytes),
                                entry.offline_task,
                                entry.summary
                            ),
                        );
                    });
                }
                if let Some(repo) = picked_repo {
                    self.forms.source = repo.to_owned();
                    self.forms.revision = "main".to_owned();
                    self.forms.select.clear();
                    self.scroll_id += 1;
                }
            });
        }
    }
}

pub(super) fn library(
    ui: &mut Ui,
    status: &vault::Overview,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
    filter: &mut String,
) {
    // Layered tiles distinguish repositories. Copies share their original's
    // motif. Color and shape carry no information about integrity or access.
    fn glyph(ui: &mut Ui, repo: &str, size: f32) {
        let (tile, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        if !ui.is_rect_visible(tile) {
            return;
        }
        let seed = repo
            .bytes()
            .fold(0u32, |n, b| n.wrapping_mul(31).wrapping_add(u32::from(b)));
        let accent = colors(ui).ink;
        let paper = colors(ui).hover;
        let p = ui.painter();
        p.rect_filled(tile, 11, paper);
        let center = tile.center();
        let unit = size / 48.;
        let point = |x, y| center + vec2(x, y) * unit;
        for (y, fill) in [(7., colors(ui).muted), (0., accent), (-7., accent)] {
            p.add(Shape::convex_polygon(
                vec![
                    point(-16., y),
                    point(0., y - 8.),
                    point(16., y),
                    point(0., y + 8.),
                ],
                fill,
                Stroke::new(1.7 * unit, paper),
            ));
        }
        let shift = if seed & 4 == 0 { 1. } else { -1. };
        for n in 0..=seed / 8 % 3 {
            let x = n as f32 * 4. - 4.;
            let y = -7. + shift * x * 0.5;
            p.line_segment(
                [point(x - 2., y + shift), point(x + 2., y - shift)],
                Stroke::new(1.6 * unit, colors(ui).canvas),
            );
        }
    }

    fn disk_state(volume: &vault::VolumeStatus) -> &'static str {
        match volume.state {
            "mounted" if volume.read_only => "Read-only",
            "mounted" => "Mounted",
            "identity_missing" => "Missing disk identity",
            "identity_mismatch" => "Different disk",
            "offline" => "Offline",
            _ => "Unavailable",
        }
    }

    let library_actions = |ui: &mut Ui| {
        if action(ui, "Add a model") {
            *go = Some(Proceed::Add);
        }
        if ui.button("Keep tools offline").clicked() {
            *go = Some(Proceed::Tools);
        }
        if ui.button("Refresh").clicked() {
            *submit = Some(Job::Open);
        }
    };
    if ui.available_width() >= 540. {
        ui.horizontal(|ui| {
            title(ui, "Library");
            ui.with_layout(Layout::right_to_left(Align::Center), library_actions);
        });
    } else {
        title(ui, "Library");
        ui.horizontal_wrapped(library_actions);
    }
    ui.add_space(5.);
    let metrics = [
        ("Saved originals", status.summary.originals, colors(ui).ink),
        ("Watches", status.summary.watch_count, colors(ui).ink),
        (
            "Publisher alerts",
            status.summary.open_alerts,
            if status.summary.open_alerts > 0 {
                colors(ui).caution
            } else {
                colors(ui).ink
            },
        ),
    ];
    if ui.available_width() >= 520. {
        ui.columns(3, |cols| {
            for (i, (col, (label, count, color))) in cols.iter_mut().zip(metrics).enumerate() {
                card(col, |ui| {
                    let start = ui.cursor().min;
                    if ui.available_width() >= 185. {
                        metric_icon(ui, start + vec2(ui.available_width() - 24., 30.), i, count);
                    }
                    note(ui, label);
                    ui.label(
                        RichText::new(count.to_string())
                            .size(27.)
                            .family(emphasis())
                            .strong()
                            .color(color),
                    );
                });
            }
        });
    } else {
        for (label, count, color) in metrics {
            ui.label(RichText::new(format!("{label}   {count}")).color(color));
        }
    }
    note(
        ui,
        "One local copy is the default. Backups are optional. ModelPrepper keeps saved models even if publisher access changes. It never deletes them automatically.",
    );
    for repo in &status.unknown_upstream_history {
        warning(
            ui,
            &format!(
                "{repo}   Publisher history is incomplete after recovery. Keep these copies. Verify files separately."
            ),
        );
    }
    if status.summary.open_alerts > 0 {
        warning(
            ui,
            "A publisher reported an access change. Verify your local copies.",
        );
        if ui.button("Review source alerts").clicked() {
            *submit = Some(Job::Events);
        }
    }

    if ui.available_width() >= 710. {
        ui.horizontal_top(|ui| {
            let width = ui.available_width();
            ui.allocate_ui_with_layout(
                vec2(width - 290., 0.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width - 290.);
                    copies(ui, status, submit, go, filter);
                },
            );
            ui.vertical(|ui| {
                ui.set_width(280.);
                storage(ui, status, submit, go);
                schedule(ui, status);
            });
        });
    } else {
        if status.preserved.is_empty() && status.replicas.is_empty() {
            copies(ui, status, submit, go, filter);
            storage(ui, status, submit, go);
        } else {
            storage(ui, status, submit, go);
            copies(ui, status, submit, go, filter);
        }
        schedule(ui, status);
    }

    fn storage(
        ui: &mut Ui,
        status: &vault::Overview,
        submit: &mut Option<Job>,
        go: &mut Option<Proceed>,
    ) {
        section(ui, "STORAGE");
        card(ui, |ui| {
            if let Some(used) = status.summary.recorded_bytes {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&status.summary.default_volume).family(emphasis()));
                    note(
                        ui,
                        &format!(
                            "{} of {}",
                            bytes(used),
                            bytes(status.summary.storage_limit_bytes)
                        ),
                    );
                });
                let ratio =
                    (used as f64 / status.summary.storage_limit_bytes.max(1) as f64).min(1.) as f32;
                ui.scope(|ui| {
                    ui.visuals_mut().extreme_bg_color = colors(ui).edge;
                    ui.add(
                        ProgressBar::new(ratio)
                            .desired_height(8.)
                            .fill(colors(ui).ink),
                    );
                });
            }
            for (index, volume) in status.volumes.iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&volume.label).family(emphasis()));
                    let writable = volume.state == "mounted" && !volume.read_only;
                    let color = if writable {
                        colors(ui).good
                    } else {
                        colors(ui).caution
                    };
                    Frame::new()
                        .inner_margin(Margin::symmetric(7, 3))
                        .corner_radius(6)
                        .fill(if writable {
                            colors(ui).good_fill
                        } else {
                            colors(ui).caution_fill
                        })
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(disk_state(volume))
                                    .size(12.)
                                    .family(emphasis())
                                    .color(color),
                            );
                        });
                    if let Some(free) = volume.available_bytes {
                        note(ui, &format!("{} free", bytes(free)));
                    }
                });
                if volume.state != "mounted" {
                    warning(
                        ui,
                        "Reconnect the original disk at its saved path or drive letter and refresh. Do not initialize a replacement here.",
                    );
                } else if volume.read_only {
                    warning(
                        ui,
                        "This disk is read-only. New copies need a writable destination.",
                    );
                }
            }
            ui.collapsing("Folders and vault ID", |ui| {
                row(ui, "Vault", &status.vault_id);
                for volume in &status.volumes {
                    row(ui, &volume.label, &volume.path.display().to_string());
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                note(
                    ui,
                    &format!("Protected   {}", status.summary.protected_originals),
                );
                note(
                    ui,
                    &format!("Backup copies   {}", status.summary.backup_copies),
                );
                note(
                    ui,
                    &format!(
                        "Without backup   {}",
                        status.summary.originals_without_backup
                    ),
                );
                note(
                    ui,
                    &format!("Unverified   {}", status.summary.unverified_copies),
                );
                note(ui, &format!("Damaged   {}", status.summary.damaged_copies));
            });
            ui.vertical(|ui| {
                if ui
                    .add(Button::new("Back up catalog").min_size(vec2(ui.available_width(), 36.)))
                    .clicked()
                {
                    *go = Some(Proceed::Backup(status.vault_id.clone()));
                }
                if ui
                    .add(Button::new("Add backup disk").min_size(vec2(ui.available_width(), 36.)))
                    .clicked()
                {
                    *go = Some(Proceed::Disk(status.vault_id.clone()));
                }
                if ui
                    .add(
                        Button::new("Retention preview")
                            .wrap()
                            .min_size(vec2(ui.available_width(), 36.)),
                    )
                    .on_hover_text(
                        "Dry-run retention and protected stash preview (deletes nothing)",
                    )
                    .clicked()
                {
                    *submit = Some(Job::RetentionPreview);
                }
                if ui
                    .add(
                        Button::new("Linked tools")
                            .wrap()
                            .min_size(vec2(ui.available_width(), 36.)),
                    )
                    .on_hover_text("Inspect model-to-tool archive links offline")
                    .clicked()
                {
                    *submit = Some(Job::ToolLinks { verify: false });
                }
            });
        });
    }

    fn schedule(ui: &mut Ui, status: &vault::Overview) {
        section(ui, "CHECK SCHEDULE");
        card(ui, |ui| {
            ui.label(
                RichText::new(format!("Frequency   {}", status.summary.check_frequency))
                    .family(emphasis()),
            );
            note(
                ui,
                "Configured frequency only. Timer status and next run are unknown.",
            );
            ui.separator();
            ui.label(format!(
                "Downloads   {}",
                if status.summary.download_window_utc == "always" {
                    "Any time".to_owned()
                } else {
                    format!("{} UTC", status.summary.download_window_utc)
                }
            ));
            note(ui, &format!("Network route   {}", status.network_route));
        });
    }
    fn copies(
        ui: &mut Ui,
        status: &vault::Overview,
        submit: &mut Option<Job>,
        go: &mut Option<Proceed>,
        filter: &mut String,
    ) {
        let empty = status.preserved.is_empty() && status.replicas.is_empty();
        if empty {
            card(ui, |ui| {
                ui.horizontal_top(|ui| {
                    if ui.available_width() >= 320. {
                        glyph(ui, "", 64.);
                    }
                    ui.vertical(|ui| {
                        ui.heading("No models saved yet");
                        note(ui, "Start with a model name or a Hugging Face link. Your first preview stays on this computer.");
                        if action(ui, "Preview a model") {
                            *go = Some(Proceed::Add);
                        }
                    });
                });
            });
            return;
        }

        section(ui, "SAVED COPIES");
        note(
            ui,
            "These are catalog records. Verify files on disk to check a copy now.",
        );

        if status.preserved.len() + status.replicas.len() > 1 || !filter.is_empty() {
            input(
                ui,
                "Filter copies",
                filter,
                "Model, disk, origin, revision or plan",
            );
            if !filter.is_empty() && ui.button("Clear filter").clicked() {
                filter.clear();
            }
        }
        let query = filter.to_lowercase();
        let rows: Vec<_> = status
            .preserved
            .iter()
            .map(|copy| ("Preserved", copy))
            .chain(status.replicas.iter().map(|copy| ("Backup", copy)))
            .filter(|(kind, copy)| {
                query.trim().is_empty() || {
                    let pinned = *kind == "Preserved"
                        && status.protected.iter().any(|p| p.plan_id == copy.plan_id);
                    let fields = [
                        *kind,
                        if pinned { "protected" } else { "" },
                        &copy.repo_id,
                        &copy.volume_label,
                        &copy.provenance,
                        &copy.resolved_revision,
                        &copy.plan_id,
                    ];
                    let text = fields.join(" ").to_lowercase();
                    query.split_whitespace().all(|word| text.contains(word))
                }
            })
            .collect();
        if rows.is_empty() {
            note(
                ui,
                "No copies match. Try a shorter name or clear the filter.",
            );
            return;
        }
        ui.push_id((&status.vault_id, &query), |ui| {
            details::pages(ui, "Copies", &rows, |ui, &(kind, copy)| {
                ui.push_id((kind, &copy.plan_id, &copy.volume_label), |ui| {
                    card(ui, |ui| {
                        let disk = status.volumes.iter().find(|v| v.label == copy.volume_label);
                        let tools = restore::is_tool(&copy.repo_id, &copy.provenance);
                        let pinned = kind == "Preserved"
                            && status.protected.iter().any(|p| p.plan_id == copy.plan_id);
                        ui.horizontal_top(|ui| {
                            if ui.available_width() >= 230. {
                                glyph(ui, &copy.repo_id, 48.);
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.;
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(&copy.repo_id)
                                                .size(17.)
                                                .family(emphasis())
                                                .strong()
                                                .color(colors(ui).ink),
                                        )
                                        .wrap(),
                                    );
                                    if pinned {
                                        Frame::new()
                                            .inner_margin(Margin::symmetric(7, 2))
                                            .corner_radius(6)
                                            .fill(colors(ui).good_fill)
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new("Protected")
                                                        .size(12.)
                                                        .family(emphasis())
                                                        .color(colors(ui).good),
                                                );
                                            });
                                    }
                                });
                                let state = disk.map_or("Unavailable", disk_state);
                                note(
                                    ui,
                                    &format!("{kind}   /   {}   /   {state}", copy.volume_label),
                                );
                                let origin = match copy.provenance.as_str() {
                                    _ if tools => "Saved tools without publisher verification",
                                    vault::PROVENANCE_LOCAL_BASELINE => {
                                        "Local import without publisher verification"
                                    }
                                    vault::PROVENANCE_LOCAL_UPSTREAM => {
                                        "Local files matched the publisher at intake"
                                    }
                                    vault::PROVENANCE_RANGED_HTTPS => {
                                        "Downloaded and checked at intake"
                                    }
                                    other => other,
                                };
                                ui.label(RichText::new(origin).size(14.).color(colors(ui).muted));
                            });
                        });
                        let revision: String = copy.resolved_revision.chars().take(12).collect();
                        ui.collapsing(format!("Revision {revision} and plan"), |ui| {
                            row(ui, "Origin", &copy.provenance);
                            row(ui, "Revision", &copy.resolved_revision);
                            row(ui, "Plan", &copy.plan_id);
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .button("Copy plan ID")
                                    .on_hover_text(format!(
                                        "Copy full 64-character plan ID for {}",
                                        copy.repo_id
                                    ))
                                    .clicked()
                                {
                                    ui.ctx().copy_text(copy.plan_id.clone());
                                }
                                if ui
                                    .button("Copy revision")
                                    .on_hover_text(format!(
                                        "Copy full commit SHA for {}",
                                        copy.repo_id
                                    ))
                                    .clicked()
                                {
                                    ui.ctx().copy_text(copy.resolved_revision.clone());
                                }
                            });
                        });
                        if disk.is_some_and(|v| v.state == "mounted") {
                            ui.horizontal_wrapped(|ui| {
                                if tools && kind == "Preserved" {
                                    restore::offer(ui, &copy.repo_id, &copy.plan_id, go);
                                }
                                let verify_btn = ui
                                    .button("Verify files on this disk")
                                    .on_hover_text(format!(
                                        "Check {} on {}",
                                        copy.repo_id, copy.volume_label
                                    ));
                                verify_btn.widget_info(|| {
                                    WidgetInfo::labeled(
                                        Role::Button,
                                        ui.is_enabled(),
                                        format!(
                                            "Verify files on this disk: {} ({})",
                                            copy.repo_id, copy.volume_label
                                        ),
                                    )
                                });
                                if verify_btn.clicked() {
                                    *submit = Some(Job::Verify {
                                        plan: copy.plan_id.clone(),
                                        volume: copy.volume_label.clone(),
                                    });
                                }
                                if kind == "Preserved" {
                                    let label = if pinned { "Unpin" } else { "Pin (protect)" };
                                    let pin_btn = ui.button(label).on_hover_text(if pinned {
                                        "Remove explicit protection pin (files stay kept)"
                                    } else {
                                        "Explicitly pin this revision in the protected stash"
                                    });
                                    pin_btn.widget_info(|| {
                                        WidgetInfo::labeled(
                                            Role::Button,
                                            ui.is_enabled(),
                                            format!("{label}: {}", copy.repo_id),
                                        )
                                    });
                                    if pin_btn.clicked() {
                                        *submit = Some(Job::SetProtect {
                                            plan: copy.plan_id.clone(),
                                            protect: !pinned,
                                        });
                                    }
                                }
                                if kind == "Preserved" && !tools {
                                    let run_btn = ui.button("Run offline").on_hover_text(format!(
                                        "Generate read-only runner commands for {}",
                                        copy.repo_id
                                    ));
                                    run_btn.widget_info(|| {
                                        WidgetInfo::labeled(
                                            Role::Button,
                                            ui.is_enabled(),
                                            format!("Run offline: {}", copy.repo_id),
                                        )
                                    });
                                    if run_btn.clicked() {
                                        *submit = Some(Job::RunnerHandoff {
                                            plan: copy.plan_id.clone(),
                                            target: modelprepper::runner::RunnerTarget::LlamaCpp,
                                        });
                                    }
                                }
                                if kind == "Preserved" && status.volumes.len() > 1 {
                                    replica::offer(ui, status, copy, submit);
                                }
                            });
                        } else {
                            note(ui, "Reconnect this disk and refresh to use the files.");
                        }
                    });
                });
            });
        });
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
        path_input(
            ui,
            "New backup file",
            path,
            "Full path including a filename such as catalog-01.sqlite3",
            Pick::Snapshot,
        );
        note(
            ui,
            "Use an existing folder outside the catalog, downloads and model folders. Existing files are never replaced.",
        );
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            row(ui, "Save to", trimmed);
            if action(ui, "Save catalog backup") {
                *submit = Some(Job::Backup {
                    vault_id: id.into(),
                    output: trimmed.into(),
                });
            }
        }
    });
    if ui.button("Cancel and reload library").clicked() {
        *submit = Some(Job::Open);
    }
}

pub(super) fn disk(ui: &mut Ui, id: &str, f: &mut Forms, submit: &mut Option<Job>) {
    section(ui, "STORAGE");
    title(ui, "Add a backup disk");
    note(
        ui,
        "Connect a separate disk and create an empty folder on it. Back up the catalog and configuration first. Pause any scheduled jobs while setting up the disk.",
    );
    card(ui, |ui| {
        row(ui, "Vault", id);
        input(ui, "Disk name", &mut f.disk_label, "For example, offsite");
        path_input(
            ui,
            "Empty folder",
            &mut f.disk_folder,
            "Full path including the drive or root folder",
            Pick::Folder,
        );
        note(
            ui,
            "Choose a folder outside the catalog, downloads and existing model folders. No models will be copied until you choose them.",
        );
        let label_trimmed = f.disk_label.trim();
        let folder_trimmed = f.disk_folder.trim();
        let folder_abs =
            !folder_trimmed.is_empty() && std::path::Path::new(folder_trimmed).is_absolute();
        if !folder_trimmed.is_empty() && !folder_abs {
            warning(ui, "Enter the full path to the empty folder or use Browse.");
        }
        let disk_ready = !label_trimmed.is_empty() && folder_abs;
        ui.add_enabled_ui(disk_ready, |ui| {
            if action(ui, "Preview backup disk") {
                *submit = Some(Job::PreviewVolume {
                    vault_id: id.into(),
                    label: label_trimmed.to_owned(),
                    folder: folder_trimmed.into(),
                });
            }
        });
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
        section(ui, "DESTINATION");
        row(ui, "Disk name", &plan.label);
        row(ui, "Folder", &plan.path.display().to_string());

        row(ui, "Free space", &bytes(plan.available_bytes));
        row(ui, "Keep free", &bytes(plan.reserve_bytes));
        ui.separator();
        row(ui, "Configuration", &plan.config.display().to_string());
        row(ui, "Vault ID", &plan.vault_id);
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

pub(super) fn events(ui: &mut Ui, status: &vault::Status, submit: &mut Option<Job>) {
    section(ui, "PUBLISHER HISTORY");
    title(ui, "Source events");
    note(
        ui,
        "Access changes recorded by watch. Refresh reads the local catalog without contacting publishers.",
    );
    if ui.button("Refresh events").clicked() {
        *submit = Some(Job::Events);
    }
    for repo in &status.unknown_upstream_history {
        warning(
            ui,
            &format!("{repo}   History incomplete after recovery. Keep these copies."),
        );
    }
    let open = status.upstream.iter().filter(|event| event.open).count();
    if open > 0 {
        warning(
            ui,
            &format!(
                "{open} open alerts. Access changes do not establish why a model is unavailable."
            ),
        );
    }
    if status.upstream.is_empty() {
        card(ui, |ui| {
            ui.heading("No access changes recorded");
            note(
                ui,
                "These are saved reports. A new source check is needed to confirm current availability.",
            );
            if ui.button("Open library").clicked() {
                *submit = Some(Job::Open);
            }
        });
    }
    details::pages(ui, "Access changes", &status.upstream, |ui, event| {
        card(ui, |ui| {
            ui.heading(&event.repo_id);
            let label = event.kind.replace('_', " ");
            if event.open {
                warning(ui, &format!("Open   /   {label}"));
            } else {
                note(ui, &format!("Resolved   /   {label}"));
            }
            row(ui, "Revision", &event.requested_revision);
            row(ui, "First seen", &event.first_seen);
            row(ui, "Last observed", &event.last_seen);
            if let Some(t) = &event.cleared_at {
                row(ui, "Resolved", t);
            }
            row(
                ui,
                "Local records",
                &format!(
                    "{} originals, {} backup copies",
                    event.local_copies, event.replicas
                ),
            );
            if event.open && event.local_copies == 0 {
                warning(
                    ui,
                    "No original recorded for this repository. Check other disks and backups.",
                );
            } else if event.suggest_backup() {
                note(
                    ui,
                    "While access is uncertain, consider a second copy on another disk if space allows. Choose individual models in Library. Keeping one local copy is fine.",
                );
            }
        });
    });
}

fn metric_icon(ui: &Ui, center: Pos2, kind: usize, count: usize) {
    let c = colors(ui);
    let (ink, fill) = if kind == 2 && count > 0 {
        (c.caution, c.caution_fill)
    } else {
        (c.ink, c.hover)
    };
    let p = ui.painter();
    p.rect_filled(Rect::from_center_size(center, Vec2::splat(44.)), 12, fill);
    let stroke = Stroke::new(1.8, ink);
    match kind {
        0 => {
            for y in [-5., 5.] {
                let c = center + vec2(0., y);
                p.rect_stroke(
                    Rect::from_center_size(c, vec2(20., 7.)),
                    2,
                    stroke,
                    StrokeKind::Middle,
                );
                p.circle_filled(c + vec2(6., 0.), 1., ink);
            }
        }
        1 => {
            p.circle_stroke(center, 10., stroke);
            p.add(Shape::line(
                vec![center - vec2(0., 6.), center, center + vec2(5., 2.)],
                stroke,
            ));
        }
        _ => {
            p.circle_stroke(center, 10., stroke);
            if count > 0 {
                p.line_segment([center - vec2(0., 5.), center + vec2(0., 1.)], stroke);
                p.circle_filled(center + vec2(0., 5.), 1.3, ink);
            } else {
                p.add(Shape::line(
                    vec![
                        center + vec2(-5., 0.),
                        center + vec2(-1., 4.),
                        center + vec2(5., -4.),
                    ],
                    stroke,
                ));
            }
        }
    }
}
