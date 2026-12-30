use super::*;

fn frame(app: &mut Desktop, context: &Context, width: f32) -> Vec<String> {
    frame_height(app, context, width, 960.)
}

fn frame_height(app: &mut Desktop, context: &Context, width: f32, height: f32) -> Vec<String> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
        ..Default::default()
    };
    let mut frame = context.run_ui(input, |ui| app.draw(ui));
    frame.textures_delta.clear();
    frame
        .shapes
        .into_iter()
        .filter_map(|shape| match shape.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn launch_and_edit_are_offline_and_fit_compact_views() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.toml");
    let mut app = Desktop::new(false);
    app.forms.config = path.display().to_string();
    let context = Context::default();
    install(&context);
    for width in [360., 720., 1100.] {
        let labels = frame(&mut app, &context, width);
        assert!(labels.iter().any(|s| s == "Preview storage"), "{labels:?}");
        assert!(
            labels.iter().any(|s| s.contains(env!("CARGO_PKG_VERSION"))),
            "{width} {labels:?}"
        );
        assert!(!labels.iter().any(|s| s == "Create empty vault"));
    }
    app.navigate(Page::Add);
    let labels = frame(&mut app, &context, 420.);
    assert!(labels.iter().any(|s| s == "Preview offline"));
    assert!(
        !labels
            .iter()
            .any(|s| s == "Contact Hugging Face and save review")
    );
    assert!(app.pending.is_none() && !path.exists());
}

#[test]
fn failed_request_clears_busy_and_keeps_form_for_retry() {
    let context = Context::default();
    let mut app = Desktop::new(false);
    let (send, receive) = mpsc::sync_channel(1);
    app.forms.source = "example/model".into();
    app.navigate(Page::Add);
    app.pending = Some(Pending {
        files: None,
        receive,
        label: "Busy",
        download: None,
    });
    app.submit(&context, Job::Open);
    send.send(Err("disk unavailable".into())).unwrap();
    app.poll(&context);
    assert!(app.pending.is_none());
    assert_eq!(app.forms.source, "example/model");
    assert_eq!(app.error.as_deref(), Some("disk unavailable"));
    app.navigate(Page::Start);
    assert!(app.error.is_none());
}

#[test]
fn catalog_backup_requires_a_destination_and_an_explicit_action() {
    let context = Context::default();
    install(&context);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.navigate(Page::Backup("vault-id".into()));
    let labels = frame(&mut app, &context, 360.);
    assert!(labels.iter().any(|s| s.contains("Model files")));
    assert!(!labels.iter().any(|s| s == "Save catalog backup"));
    app.forms.backup = "snapshot.sqlite3".into();
    for width in [360., 960.] {
        let labels = frame(&mut app, &context, width);
        assert!(
            labels.iter().any(|s| s == "Save catalog backup"),
            "{labels:?}"
        );
        assert!(labels.iter().any(|s| s.contains("private data")));
        assert!(app.pending.is_none());
    }
}

#[test]
fn recovery_preview_waits_for_confirmation_and_reports_a_damaged_bundle() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("config.toml");
    let run = |job| engine::run(&path, job, |_, _| true);
    let setup = vault::setup(
        &path,
        Some(&root.join("vault")),
        Some("2MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let config = modelprepper::Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("file"), b"fixture").unwrap();
    let copy = vault::import_baseline(
        &config,
        &source,
        "example/model",
        &"a".repeat(40),
        "primary",
    )
    .unwrap();
    assert!(run(Job::PreviewRecovery).is_err());
    fs::rename(&setup.catalog, root.join("saved")).unwrap();
    fs::write(copy.path.join("file"), b"changed").unwrap();
    let preview = run(Job::PreviewRecovery).unwrap();
    let mut app = Desktop::new(false);
    app.navigate(Page::Report(Box::new(preview)));
    let context = Context::default();
    install(&context);
    for width in [360., 960.] {
        let labels = frame(&mut app, &context, width);
        assert!(
            labels.iter().any(|s| s == "Rebuild missing catalog"),
            "{labels:?}"
        );
        assert!(app.pending.is_none() && !setup.catalog.exists());
    }
    let Page::Report(report) = app.page else {
        panic!()
    };
    let Report::Recovery(preview) = *report else {
        panic!()
    };
    let result = run(Job::Recover(preview)).unwrap();
    let Report::Rebuilt(rebuilt) = &result else {
        panic!()
    };
    assert_eq!(rebuilt.status, "partial");
    assert_eq!(rebuilt.custody_count, 0);
    assert!(!rebuilt.damaged.is_empty() && !rebuilt.approvals_transferred);
    app.page = Page::Report(Box::new(result));
    let labels = frame(&mut app, &context, 360.);
    assert!(labels.iter().any(|s| s == "Partial recovery"));
    assert!(labels.iter().any(|s| s.contains("No models recovered")));
    assert_eq!(fs::read(copy.path.join("file")).unwrap(), b"changed");
}

#[test]
fn register_disk_needs_the_current_vault_and_an_explicit_confirmation() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("config.toml");
    let config = vault::setup(
        &path,
        Some(&root.join("vault")),
        Some("2MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let folder = root.join("second");
    fs::create_dir(&folder).unwrap();
    let run = |job| engine::run(&path, job, |_, _| true);
    let preview = |vault_id: String| {
        run(Job::PreviewVolume {
            vault_id,
            label: "second".into(),
            folder: folder.clone(),
        })
    };
    assert!(preview("wrong".into()).is_err());
    let mut app = Desktop::new(false);
    app.in_vault = true;
    let preview = preview(config.vault_id.unwrap()).unwrap();
    app.navigate(Page::Report(Box::new(preview)));
    let context = Context::default();
    install(&context);
    for width in [360., 960.] {
        let labels = frame(&mut app, &context, width);
        assert!(
            labels.iter().any(|s| s.contains("Shares a filesystem")),
            "{labels:?}"
        );
        assert!(labels.iter().any(|s| s == "Register backup disk"));
        assert!(fs::read_dir(&folder).unwrap().next().is_none());
    }
    let Page::Report(page) = app.page else {
        panic!()
    };
    let Report::Volume(plan) = *page else {
        panic!()
    };
    let Report::Volume(done) = run(Job::Register(plan)).unwrap() else {
        panic!()
    };
    assert_eq!(done.status, "volume_registered");
    let Report::Library(library) = run(Job::Open).unwrap() else {
        panic!()
    };
    assert_eq!(library.volumes.len(), 2);
    assert!(library.replicas.is_empty());
}

#[test]
fn library_and_source_events_use_only_local_records_at_all_widths() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("vault.toml");
    vault::setup(
        &path,
        Some(&root.join("store")),
        Some("5MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("file"), b"fixture").unwrap();
    let config = modelprepper::Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    let first = vault::import_baseline(
        &config,
        &source,
        "example/orchard",
        &"a".repeat(40),
        "primary",
    )
    .unwrap();
    vault::import_baseline(
        &config,
        &source,
        "example/field-guide",
        &"b".repeat(40),
        "primary",
    )
    .unwrap();
    let run = |job| engine::run(&path, job, |_, _| true).unwrap();
    let Report::Library(snapshot) = run(Job::Open) else {
        panic!()
    };
    assert_eq!(snapshot.summary.originals_without_backup, 2);
    assert!(snapshot.summary.next_run.is_none() && snapshot.summary.timer_installed.is_none());
    let backup = root.join("spare");
    fs::create_dir(&backup).unwrap();
    let token = vault::register_volume(&path, "spare", &backup, None)
        .unwrap()
        .confirmation;
    vault::register_volume(&path, "spare", &backup, Some(&token)).unwrap();
    let config = modelprepper::Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    vault::replica(&config, &first.plan_id, "spare").unwrap();
    let Report::Library(snapshot) = run(Job::Open) else {
        panic!()
    };
    assert_eq!(snapshot.summary.originals_without_backup, 1);
    assert_eq!(snapshot.summary.originals, 2);
    assert_eq!(snapshot.summary.backup_copies, 1);
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.navigate(Page::Report(Box::new(Report::Library(snapshot))));
    for width in [360., 860., 1190.] {
        let labels = frame(&mut app, &ctx, width);
        for metric in ["Saved originals", "Watches", "Publisher alerts"] {
            assert!(labels.iter().any(|s| s.starts_with(metric)), "{labels:?}");
        }
        assert!(labels.iter().any(|s| s == "Keep tools offline"));
        assert!(
            labels
                .iter()
                .any(|s| s.contains("never deletes them automatically"))
        );
        assert!(labels.iter().any(|s| s == "Backup copies   1"));
        assert!(labels.iter().any(|s| s.contains("Backups are optional")));
        assert!(
            labels.iter().any(|s| s.contains("Without backup")),
            "{labels:?}"
        );
        if width > 1000. {
            assert!(labels.iter().any(|s| s == "Add backup disk"));
        }
        assert!(labels.iter().any(|s| s == "Settings"));
    }
    app.forms.filter = "field-guide".into();
    let labels = frame(&mut app, &ctx, 1190.);
    assert!(
        labels
            .iter()
            .any(|s| s == "Check original for a second copy")
    );
    app.forms.filter = "ORCHARD spare".into();
    let labels = frame(&mut app, &ctx, 1190.);
    assert!(labels.iter().any(|s| s == "example/orchard"), "{labels:?}");
    assert!(!labels.iter().any(|s| s == "example/field-guide"));
    app.forms.filter = "no such name".into();
    assert!(
        frame(&mut app, &ctx, 1190.)
            .iter()
            .any(|s| s.starts_with("No copies match"))
    );
    app.navigate(Page::Report(Box::new(run(Job::Events))));
    assert!(
        frame(&mut app, &ctx, 360.)
            .iter()
            .any(|s| s == "No access changes recorded")
    );
    app.navigate(Page::Report(Box::new(run(Job::Settings))));
    assert!(
        frame(&mut app, &ctx, 1190.)
            .iter()
            .any(|s| s == "Edit check frequency")
    );
    assert!(app.pending.is_none());
}

#[test]
fn schedule_preview_uses_the_selected_cli_and_saved_window_without_installing() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("vault.toml");
    let setup = vault::setup(
        &path,
        Some(&root.join("vault")),
        Some("2MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    modelprepper::settings::set(&path, "download-window", "22:00-06:00").unwrap();
    let original = fs::read(&path).unwrap();
    let run = |job| engine::run(&path, job, |_, _| true);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.forms.config = path.display().to_string();
    let ctx = Context::default();
    install(&ctx);
    app.navigate(Page::Report(Box::new(run(Job::Settings).unwrap())));
    let labels = frame(&mut app, &ctx, 960.);
    assert!(labels.iter().any(|s| s == "Show schedule preview"));
    assert!(!labels.iter().any(|s| s == "Installed ModelPrepper CLI"));

    let binary = root.join("test cli.exe");
    for invalid in ["modelprepper".into(), root.clone(), binary.clone()] {
        assert!(run(Job::PreviewSchedule(invalid)).is_err());
    }
    // An inert fixture exercises path validation without a runnable CLI.
    fs::write(&binary, b"fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(run(Job::PreviewSchedule(binary.clone())).is_err());
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let expected = modelprepper::cli::preview_schedule(&path, &binary).unwrap();
    assert!(!expected.transfer_authorized);
    let screen = run(Job::PreviewSchedule(binary)).unwrap();
    app.navigate(Page::Report(Box::new(screen)));
    for width in [360., 1120.] {
        let labels = frame(&mut app, &ctx, width);
        assert!(
            labels
                .iter()
                .any(|s| s.contains("Host timer status is unknown"))
        );
        assert!(labels.iter().any(|s| s == "Preview schedule"));
        assert!(labels.contains(&expected.calendar), "{labels:?}");
        assert!(labels.contains(&expected.timezone), "{labels:?}");
        assert!(labels.iter().any(|s| s == "22:00-06:00"), "{labels:?}");
        assert!(!labels.iter().any(|s| s == "Install schedule"));
    }
    assert!(app.pending.is_none() && !setup.staging.exists());
    assert_eq!(original, fs::read(path).unwrap());
}

#[test]
fn appearance_follows_system_or_explicit_override_without_mutating_forms() {
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.forms.budget = "100PB".into();
    for (choice, host, expected) in [
        (ThemePreference::System, Some(Theme::Dark), true),
        (ThemePreference::System, Some(Theme::Light), false),
        (ThemePreference::Light, Some(Theme::Dark), false),
        (ThemePreference::Dark, Some(Theme::Light), true),
        (ThemePreference::System, None, false),
    ] {
        ctx.set_theme(choice);
        for width in [360., 1120.] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 960.))),
                system_theme: host,
                ..Default::default()
            };
            let mut rendered = ctx.run_ui(input, |ui| {
                assert_eq!(ui.visuals().dark_mode, expected);
                app.draw(ui);
            });
            rendered.textures_delta.clear();
            assert_eq!(app.forms.budget, "100PB");
            assert!(app.pending.is_none());
        }
    }
}

#[test]
fn both_palettes_keep_readable_text_on_neutral_and_status_surfaces() {
    fn luminance(color: Color32) -> f32 {
        let [r, g, b, _] = color.to_array().map(|v| {
            let value = f32::from(v) / 255.;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    for dark in [true, false] {
        let c = Palette::new(dark);
        for (foreground, background) in [
            (c.ink, c.canvas),
            (c.ink, c.panel),
            (c.ink, c.selected),
            (c.muted, c.panel),
            (c.muted, c.sidebar),
            (c.good, c.good_fill),
            (c.caution, c.caution_fill),
        ] {
            let a = luminance(foreground);
            let b = luminance(background);
            assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
        }
    }
}

#[test]
fn restore_tools_requires_an_original_and_a_reviewed_new_folder() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("config.toml");
    let setup = vault::setup(
        &path,
        Some(&root.join("vault")),
        Some("5MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let source = root.join("source");
    let parent = root.join("restore here");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::write(source.join("notes.txt"), b"offline").unwrap();
    let run = |job| engine::run(&path, job, |_, _| true);
    let keep = |confirm| {
        run(Job::Tools {
            name: "sample".into(),
            path: source.clone(),
            confirm,
        })
        .unwrap()
    };
    let Report::Tools(plan) = keep(None) else {
        panic!()
    };
    let Report::Tools(saved) = keep(Some(plan.preview)) else {
        panic!()
    };
    assert!(!restore::is_tool(
        "org/model",
        vault::PROVENANCE_LOCAL_BASELINE
    ));
    assert!(!restore::is_tool(
        &saved.repo_id,
        vault::PROVENANCE_RANGED_HTTPS
    ));
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.forms.config = path.display().to_string();
    app.navigate(Page::Report(Box::new(run(Job::Open).unwrap())));
    assert!(
        frame(&mut app, &ctx, 1190.)
            .iter()
            .any(|s| s == "Restore tools")
    );

    let verified = run(Job::Verify {
        plan: saved.plan_id.clone(),
        volume: "primary".into(),
    })
    .unwrap();
    app.navigate(Page::Report(Box::new(verified)));
    assert!(
        frame(&mut app, &ctx, 1190.)
            .iter()
            .any(|s| s == "Restore tools")
    );
    let restore = |target: &std::path::Path, confirm| {
        run(Job::RestoreTools {
            plan: saved.plan_id.clone(),
            parent: target.to_path_buf(),
            confirm,
        })
    };
    assert!(restore(std::path::Path::new("relative"), None).is_err());
    assert!(restore(&setup.models, None).is_err());
    assert!(restore(&parent.join("missing"), None).is_err());
    let Report::ToolRestore(review) = restore(&parent, None).unwrap() else {
        panic!()
    };
    assert!(!review.restored && !review.transfer_authorized);
    assert_eq!(review.destination.parent(), Some(parent.as_path()));
    let output = review.destination.clone();
    let token = review.preview.clone();
    app.navigate(Page::Report(Box::new(Report::ToolRestore(review))));
    for width in [360., 1190.] {
        let labels = frame(&mut app, &ctx, width);
        assert!(labels.iter().any(|s| s == "Review restore"));
        assert!(labels.iter().any(|s| s == "New folder"));
        assert!(labels.iter().any(|s| s == "notes.txt"));
        if width > 1000. {
            assert!(labels.iter().any(|s| s == "Create folder and copy files"));
        }
    }
    assert!(app.pending.is_none() && !output.exists());
    let mut escaped = ctx.run_ui(key_input(Key::Escape), |ui| {
        assert!(matches!(app.content(ui), Some(Job::Open)));
    });
    escaped.textures_delta.clear();
    assert!(!output.exists());
    assert!(restore(&parent, Some("stale".into())).is_err());
    assert!(!output.exists());
    let stored_notes = saved.destination.join("notes.txt");
    fs::write(&stored_notes, b"changed").unwrap();
    assert!(restore(&parent, Some(token.clone())).is_err());
    assert!(!output.exists());
    fs::write(&stored_notes, b"offline").unwrap();
    let Report::ToolRestore(receipt) = restore(&parent, Some(token.clone())).unwrap() else {
        panic!()
    };
    assert!(receipt.restored && !receipt.transfer_authorized);
    assert_eq!(fs::read(output.join("notes.txt")).unwrap(), b"offline");
    assert_eq!(
        fs::read(saved.destination.join("notes.txt")).unwrap(),
        b"offline"
    );
    app.navigate(Page::Report(Box::new(Report::ToolRestore(receipt))));
    let labels = frame(&mut app, &ctx, 1190.);
    assert!(labels.iter().any(|s| s == "Tool files restored"));
    assert!(!labels.iter().any(|s| s == "Create folder and copy files"));
    fs::write(output.join("notes.txt"), b"mine").unwrap();
    assert!(restore(&parent, Some(token)).is_err());
    assert_eq!(fs::read(output.join("notes.txt")).unwrap(), b"mine");
}

#[test]
fn desktop_restores_catalog_snapshot_into_missing_catalog() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = root.join("config.toml");
    vault::setup(
        &config,
        Some(&root.join("vault")),
        Some("5MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let run = |job| engine::run(&config, job, |_, _| true);
    let snap = root.join("desktop-snap.sqlite3");
    let Report::Library(overview) = run(Job::Open).unwrap() else {
        panic!()
    };
    let Report::Backup(backup) = run(Job::Backup {
        vault_id: overview.vault_id.clone(),
        output: snap.clone(),
    })
    .unwrap() else {
        panic!()
    };
    let loaded = vault::locate(
        &modelprepper::Config::parse(&fs::read_to_string(&config).unwrap()).unwrap(),
        &config,
    )
    .unwrap();
    for name in [
        "catalog.sqlite3",
        "catalog.sqlite3-wal",
        "catalog.sqlite3-shm",
    ] {
        let _ = fs::remove_file(loaded.catalog_path.join(name));
    }
    let Report::CatalogRestored(restored) = run(Job::RestoreSnapshot {
        snapshot: snap,
        sha256: Some(backup.sha256.clone()),
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(restored.vault_id, backup.vault_id);
    let ctx = Context::default();
    let mut app = Desktop::new(false);
    app.navigate(Page::Report(Box::new(Report::CatalogRestored(restored))));
    let labels = frame(&mut app, &ctx, 1190.);
    assert!(labels.iter().any(|s| s == "Catalog snapshot restored"));
    assert!(labels.iter().any(|s| s == "Inspect restored library"));
}

#[test]
fn add_screen_shows_starter_models_and_retention_dry_run_renders_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = root.join("config.toml");
    vault::setup(
        &config,
        Some(&root.join("vault")),
        Some("5MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let src = root.join("baseline");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("weights.bin"), b"tiny-weights").unwrap();
    let loaded = vault::locate(
        &modelprepper::Config::parse(&std::fs::read_to_string(&config).unwrap()).unwrap(),
        &config,
    )
    .unwrap();
    let imported =
        vault::import_baseline(&loaded, &src, "example/tiny", &"a".repeat(40), "primary").unwrap();

    let run = |job| engine::run(&config, job, |_, _| true);

    // Pin and verify Protected badge appears in Library.
    let Report::Library(pinned) = run(Job::SetProtect {
        plan: imported.plan_id.clone(),
        protect: true,
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(pinned.summary.protected_originals, 1);

    let ctx = Context::default();
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.navigate(Page::Report(Box::new(Report::Library(pinned))));
    let lib_labels = frame(&mut app, &ctx, 1190.);
    assert!(lib_labels.iter().any(|s| s == "Protected"));
    assert!(lib_labels.iter().any(|s| s == "Unpin"));
    assert!(lib_labels.iter().any(|s| s == "Retention preview"));

    // Unpin restores Pin (protect).
    let Report::Library(unpinned) = run(Job::SetProtect {
        plan: imported.plan_id,
        protect: false,
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(unpinned.summary.protected_originals, 0);

    // Retention dry-run preview renders without mutating the vault.
    let Report::Retention(ret) = run(Job::RetentionPreview).unwrap() else {
        panic!()
    };
    assert!(ret.dry_run);
    assert!(!ret.vault_mutated);
    app.navigate(Page::Report(Box::new(Report::Retention(ret))));
    let ret_labels = frame(&mut app, &ctx, 1190.);
    assert!(
        ret_labels
            .iter()
            .any(|s| s == "Protected stash and retention preview")
    );
    assert!(ret_labels.iter().any(|s| s == "Back to library"));

    // Add screen renders offline starter models with hardware fit.
    app.navigate(Page::Add);
    let add_labels = frame(&mut app, &ctx, 1190.);
    assert!(
        add_labels
            .iter()
            .any(|s| s == "STARTER MODELS (OFFLINE FIT)")
    );
    assert!(add_labels.iter().any(|s| s == "Use"));
    assert!(
        add_labels
            .iter()
            .any(|s| s == "Search Hugging Face (bounded)")
    );

    // Linked tools view renders offline.
    let Report::ToolLinks(links) = run(Job::ToolLinks { verify: false }).unwrap() else {
        panic!()
    };
    app.navigate(Page::Report(Box::new(Report::ToolLinks(links))));
    let link_labels = frame(&mut app, &ctx, 1190.);
    assert!(
        link_labels
            .iter()
            .any(|s| s == "Model and tool archive links")
    );
    assert!(link_labels.iter().any(|s| s == "Verify on disk"));

    // Settings screen includes the retention controls, offline language catalog, and recovery locator sections.
    let Report::Settings(settings) = run(Job::Settings).unwrap() else {
        panic!()
    };
    app.navigate(Page::Report(Box::new(Report::Settings(settings))));
    let set_labels = frame_height(&mut app, &ctx, 1190., 2400.);
    assert!(set_labels.iter().any(|s| s == "Retention mode"));
    assert!(set_labels.iter().any(|s| s == "Language (offline catalog)"));
    assert!(
        set_labels
            .iter()
            .any(|s| s == "Shortcuts, glossary & CLI companion")
    );
    assert!(
        set_labels
            .iter()
            .any(|s| s == "Verify offline recovery locator")
    );
    assert!(set_labels.iter().any(|s| s == "ABOUT"));
    assert!(
        set_labels
            .iter()
            .any(|s| s.contains("only after you press the button"))
    );
    assert!(set_labels.iter().any(|s| s == "Check for updates"));
    assert!(set_labels.iter().any(|s| s == "Preview channel"));
    app.navigate(Page::Report(Box::new(Report::DesktopUpdate(Box::new(
        modelprepper::update::UpdateReport {
            schema_version: 1,
            status: "update_available",
            current_version: "0.20.1".into(),
            target_version: Some("0.21.0".into()),
            target_tag: Some("v0.21.0".into()),
            release_url: Some(
                "https://github.com/blisspixel/ModelPrepper/releases/tag/v0.21.0".into(),
            ),
            asset_name: Some("modelprepper-v0.21.0-desktop-x86_64-unknown-linux-gnu.tar.gz".into()),
            sha256: None,
            sha512: None,
            update_available: true,
            updated: false,
            prerelease: true,
            network_contact: true,
            installed_path: None,
            guidance: None,
        },
    )))));
    let offer = frame(&mut app, &ctx, 360.);
    assert!(offer.iter().any(|s| s == "A newer release is available"));
    assert!(offer.iter().any(|s| s == "Download verified archive"));
    assert!(offer.iter().any(|s| s.contains(env!("CARGO_PKG_VERSION"))));
    app.navigate(Page::Report(Box::new(Report::DesktopUpdate(Box::new(
        modelprepper::update::UpdateReport {
            schema_version: 1,
            status: "verified",
            current_version: "0.20.1".into(),
            target_version: Some("0.21.0".into()),
            target_tag: Some("v0.21.0".into()),
            release_url: None,
            asset_name: None,
            sha256: None,
            sha512: None,
            update_available: true,
            updated: false,
            prerelease: true,
            network_contact: true,
            installed_path: None,
            guidance: Some("Checksums matched. The current install was not changed.".into()),
        },
    )))));
    let saved = frame(&mut app, &ctx, 360.);
    assert!(saved.iter().any(|s| s == "Verified archive saved"));
    assert!(!saved.iter().any(|s| s == "Download verified archive"));
    let mut escaped = ctx.run_ui(key_input(Key::Escape), |ui| {
        assert!(matches!(app.content(ui), Some(Job::Settings)));
    });
    escaped.textures_delta.clear();
    assert!(app.pending.is_none());

    // Offline local model news inbox renders without network contact.
    let feed_dir = tempfile::tempdir().unwrap();
    let feed_path = feed_dir.path().join("model-news.json");
    std::fs::write(
        &feed_path,
        r#"{
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Model News",
            "items": [{
                "id": "1",
                "title": "Example 7B weights published",
                "url": "https://example.org/post",
                "date_published": "2026-12-10T00:00:00Z"
            }]
        }"#,
    )
    .unwrap();
    let Report::NewsInbox(news) = run(Job::NewsCheck { path: feed_path }).unwrap() else {
        panic!()
    };
    assert!(!news.network_contact);
    assert!(!news.transfer_authorized);
    app.navigate(Page::Report(Box::new(Report::NewsInbox(news))));
    let news_labels = frame(&mut app, &ctx, 420.);
    assert!(
        news_labels
            .iter()
            .any(|s| s == "Local model news feed review")
    );
    assert!(
        news_labels
            .iter()
            .any(|s| s == "Example 7B weights published")
    );

    // Offline missing feed surfaces per-feed failure details cleanly.
    let Report::NewsInbox(missing_news) = run(Job::NewsCheck {
        path: feed_dir.path().join("does-not-exist.json"),
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(missing_news.unavailable_feed_count, 1);
    app.navigate(Page::Report(Box::new(Report::NewsInbox(missing_news))));
    let missing_labels = frame(&mut app, &ctx, 420.);
    assert!(missing_labels.iter().any(|s| s.contains("unavailable")));

    // Offline recovery locator qualification renders without network contact.
    let locator_path = feed_dir.path().join("locator.json");
    std::fs::write(
        &locator_path,
        format!(
            r#"{{
                "schema_version": 1,
                "source_id": "openface",
                "locator_uri": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
                "witness_signature": "ed25519:deadbeef",
                "repo_id": "example/alpha",
                "revision": "{}",
                "representation": "original",
                "files": [{{
                    "path": "model.safetensors",
                    "size_bytes": 16,
                    "digest_kind": "sha256",
                    "digest_value": "{}"
                }}]
            }}"#,
            "a".repeat(40),
            "b".repeat(64)
        ),
    )
    .unwrap();
    let Report::Locator(loc) = run(Job::VerifyLocator {
        plan: None,
        manifest: locator_path,
    })
    .unwrap() else {
        panic!()
    };
    assert!(!loc.network_contact);
    assert!(!loc.transfer_authorized);
    assert!(loc.witness_signature_present);
    assert!(loc.scope_note().contains("No saved review"));
    assert!(loc.signature_label().contains("not authenticated"));
    app.navigate(Page::Report(Box::new(Report::Locator(loc))));
    let loc_labels = frame(&mut app, &ctx, 420.);
    assert!(
        loc_labels
            .iter()
            .any(|s| s == "Recovery locator qualification")
    );
    assert!(
        loc_labels
            .iter()
            .any(|s| s.contains("Present (third-party only"))
    );

    // Offline discovery snapshot loads into Report::Discovery without network contact.
    let disc_path = feed_dir.path().join("hub-discovery.json");
    std::fs::write(
        &disc_path,
        r#"{
            "schema_version": 1,
            "retrieved_at_utc": "2026-12-15T12:00:00Z",
            "publisher_host": "huggingface.co",
            "network_route": "direct",
            "query": { "search": "qwen", "limit": 10, "max_pages": 1 },
            "pages_fetched": 1,
            "partial": false,
            "truncated_at_page_limit": false,
            "candidates": [{
                "position": 0,
                "repo_id": "Qwen/Qwen2.5-0.5B-Instruct",
                "pipeline_tag": "text-generation",
                "downloads": 100,
                "likes": 10,
                "gated": false,
                "private": false
            }],
            "ranked": false,
            "absence_implies_removal": false,
            "license_verified": false,
            "transfer_authorized": false,
            "network_contact": true,
            "guidance": "Snapshot only."
        }"#,
    )
    .unwrap();
    let Report::Discovery(snap) = run(Job::LoadDiscoverySnapshot { path: disc_path }).unwrap()
    else {
        panic!()
    };
    assert!(!snap.network_contact);
    assert!(!snap.transfer_authorized);
    app.navigate(Page::Report(Box::new(Report::Discovery(snap))));
    let disc_labels = frame(&mut app, &ctx, 420.);
    assert!(
        disc_labels
            .iter()
            .any(|s| s == "Qwen/Qwen2.5-0.5B-Instruct")
    );

    // Invalid Job::LinkTools returns a clear error without panicking.
    assert!(
        run(Job::LinkTools {
            model_plan_id: "0".repeat(64),
            tool_plan_id: "1".repeat(64),
            note: Some("cpu runtime".into()),
        })
        .is_err()
    );
}

#[test]
fn compact_empty_library_offers_preview_before_storage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("vault.toml");
    vault::setup(
        &path,
        Some(&root.join("store")),
        Some("5MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.navigate(Page::Report(Box::new(
        engine::run(&path, Job::Open, |_, _| true).unwrap(),
    )));
    let labels = frame(&mut app, &ctx, 360.);
    let pos = |label| {
        labels
            .iter()
            .position(|s| s == label)
            .unwrap_or_else(|| panic!("{label} missing in {labels:?}"))
    };
    assert!(pos("Preview a model") < pos("STORAGE"));
}

#[test]
fn error_guidance_keeps_codes_in_details() {
    for (code, hint) in [
        ("input_read_failed", "permissions"),
        ("config_not_found", "Browse"),
        ("tool_restore_incomplete", "partial folder"),
        ("setup_changed", "preview"),
        ("writer_busy", "Wait"),
        ("volume_unavailable", "Reconnect"),
        ("source_unavailable", "connection"),
        ("catalog_upgrade_required", "earlier schema"),
        ("symlink_rejected", "ordinary local folder"),
        ("invalid_proxy", "proxy"),
        ("invalid_manifest", "recovery manifest"),
        ("invalid_discovery_query", "discovery"),
        ("unsupported_platform", "operating system"),
        ("release_invalid", "could not be verified"),
        ("plan_not_stored", "no longer in the catalog"),
        ("destination_conflict", "already exists"),
        ("vault_not_ready", "configuration"),
        ("stale_policy", "Settings or review state"),
        ("approval_required", "Approve"),
        ("copy_blocked", "cannot be copied"),
        ("invalid_source", "existing folder"),
        ("unknown", "details"),
    ] {
        let message = format!("{code}: C:\\vault (os error 2)");
        let advice = error_advice(&message);
        assert!(advice.contains(hint) && !advice.contains(code) && !advice.contains("os error"));
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut app = Desktop::new(false);
        app.error = Some(message.clone());
        let mut output = ctx.run_ui(RawInput::default(), |ui| app.draw(ui));
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(advice) || node.value() == Some(advice)),
            "{code}"
        );
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some(&message) || node.value() == Some(&message))
        );
    }
}

#[test]
fn close_requests_prompt_only_while_a_worker_is_active() {
    for kind in ["idle", "verify", "fetch"] {
        let mut app = Desktop::new(false);
        let (_send, receive) = mpsc::sync_channel(1);
        if kind != "idle" {
            app.pending = Some(Pending {
                files: None,
                receive,
                label: kind,
                download: (kind == "fetch").then(|| ("example/model".into(), Default::default())),
            });
        }
        let ctx = Context::default();
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        let mut output = ctx.run_ui(input, |ui| app.poll(ui.ctx()));
        output.textures_delta.clear();
        let blocked = output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, ViewportCommand::CancelClose));
        assert_eq!(blocked, kind != "idle");
        assert_eq!(app.closing == Closing::Ask, blocked);
    }
}

pub(super) fn key_input(key: Key) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1160., 900.))),
        events: vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        ..Default::default()
    }
}

#[test]
fn file_progress_keeps_the_underlying_form_visible_and_stops_at_a_boundary() {
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    let (_send, receive) = mpsc::sync_channel(1);
    let progress = transfer::Progress::default();
    assert!(progress.checkpoint(1, 4));
    app.pending = Some(Pending {
        receive,
        label: "Verifying",
        download: None,
        files: Some((Work::Verify, progress.clone())),
    });
    let labels = frame(&mut app, &ctx, 1160.);
    assert!(labels.iter().any(|s| s.contains("1 of 4")));
    assert!(labels.iter().any(|s| s == "Stop after current file"));
    assert!(labels.iter().any(|s| s == "Preview storage"));
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(RawInput::default(), |ui| app.draw(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| node.role()
        == eframe::egui::accesskit::Role::ProgressIndicator
        && node.numeric_value() == Some(25.0)));
    progress.pause();
    assert!(!progress.checkpoint(2, 4));
    let labels = frame(&mut app, &ctx, 1160.);
    assert!(labels.iter().any(|s| s.contains("Stopping after")));
}

#[test]
fn tab_walk_follows_library_sidebar_order() {
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    let mut previous_y = 0.;
    let _ = frame(&mut app, &ctx, 1160.);
    for _ in 0..5 {
        let mut output = ctx.run_ui(key_input(Key::Tab), |ui| app.draw(ui));
        output.textures_delta.clear();
        let id = ctx
            .memory(|m| m.focused())
            .expect("navigation item focused");
        let rect = ctx.read_response(id).unwrap().rect;
        assert!(
            rect.center().x < 216. && rect.center().y > previous_y && rect.bottom() <= 900.,
            "{rect:?}"
        );
        previous_y = rect.center().y;
    }
    assert!(app.pending.is_none());
}

fn shortcut_input(key: Key) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1160., 900.))),
        events: vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
        ..Default::default()
    }
}

fn finish_job(app: &mut Desktop, ctx: &Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.pending.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for background desktop job"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        let _ = frame(app, ctx, 1160.);
    }
}

fn tab_until_focused(
    app: &mut Desktop,
    ctx: &Context,
    target_label: &str,
    max_steps: usize,
) -> Option<Id> {
    tab_in_viewport(
        app,
        ctx,
        target_label,
        max_steps,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1160., 900.))),
            ..Default::default()
        },
    )
}

fn tab_in_viewport(
    app: &mut Desktop,
    ctx: &Context,
    target_label: &str,
    max_steps: usize,
    viewport: RawInput,
) -> Option<Id> {
    ctx.enable_accesskit();
    let screen = viewport.screen_rect.unwrap();
    for _ in 0..max_steps {
        let mut input = viewport.clone();
        input.events = key_input(Key::Tab).events;
        let mut output = ctx.run_ui(input, |ui| app.draw(ui));
        output.textures_delta.clear();
        if let Some(focused) = ctx.memory(|m| m.focused()) {
            // Frame 1 after Tab detects the new focus and schedules scroll_to_rect;
            // Frame 2 lays out ScrollArea at the updated offset.
            for _ in 0..2 {
                let mut repaint = ctx.run_ui(viewport.clone(), |ui| app.draw(ui));
                repaint.textures_delta.clear();
            }
            if let Some(resp) = ctx.read_response(focused) {
                let label = output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .and_then(|tree| {
                        tree.nodes
                            .iter()
                            .find(|(id, _)| id.0 == focused.value())
                            .and_then(|(_, node)| node.label())
                    });
                assert!(
                    screen.contains_rect(resp.rect),
                    "focused control {label:?} {:?} outside {screen:?} at scale {} before {target_label}",
                    resp.rect,
                    ctx.pixels_per_point()
                );
            }
            if let Some(tree) = output.platform_output.accesskit_update {
                let matches_target = tree.nodes.iter().any(|(node_id, node)| {
                    node_id.0 == focused.value()
                        && node.label().is_some_and(|label| {
                            label == target_label || label.starts_with(&format!("{target_label}: "))
                        })
                });
                if matches_target {
                    return Some(focused);
                }
            }
        }
    }
    None
}

#[test]
fn narrow_high_dpi_keyboard_focus_reaches_offline_actions_without_clipping() {
    let dir = tempfile::tempdir().unwrap();
    for (scale, height) in [(1.25, 480.), (1.5, 420.), (2., 360.)] {
        let ctx = Context::default();
        install(&ctx);
        let mut app = Desktop::new(false);
        app.forms.config = dir.path().join("vault.toml").display().to_string();
        let mut viewport = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., height))),
            ..Default::default()
        };
        viewport
            .viewports
            .get_mut(&viewport.viewport_id)
            .unwrap()
            .native_pixels_per_point = Some(scale);
        for (page, label) in [
            (Page::Start, "Preview storage"),
            (Page::Add, "Preview offline"),
        ] {
            app.navigate(page);
            app.in_vault = matches!(app.page, Page::Add);
            let mut first = ctx.run_ui(viewport.clone(), |ui| app.draw(ui));
            first.textures_delta.clear();
            let id = tab_in_viewport(&mut app, &ctx, label, 35, viewport.clone())
                .unwrap_or_else(|| panic!("{label} unreachable at scale {scale}"));
            assert_eq!(ctx.pixels_per_point(), scale);
            let response = ctx.read_response(id).unwrap();
            assert_eq!(
                response.interact_rect, response.rect,
                "{label} clipped at scale {scale}"
            );
            assert!(app.pending.is_none());
        }
    }
    assert!(dir.path().read_dir().unwrap().next().is_none());
}

#[test]
fn keyboard_walkthrough_covers_setup_add_review_confirm_pause_verify_and_escape() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config_path = root.join("vault.toml");
    let vault_root = root.join("vault");

    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.forms.config = config_path.display().to_string();
    app.forms.root = vault_root.display().to_string();
    app.forms.budget = "20MB".into();
    app.forms.reserve = "1MB".into();

    // 1. Setup via Tab + Enter: Preview storage -> Report::Setup -> Create empty vault.
    let _ = frame(&mut app, &ctx, 1160.);
    assert!(
        tab_until_focused(&mut app, &ctx, "Preview storage", 30).is_some(),
        "Preview storage button should be reachable via Tab"
    );
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    finish_job(&mut app, &ctx);
    assert!(
        matches!(&app.page, Page::Report(r) if matches!(r.as_ref(), Report::Setup(_))),
        "Preview storage via Enter should open Report::Setup"
    );
    let _ = frame(&mut app, &ctx, 1160.);

    // Escape on Setup preview returns to Page::Start without creating files.
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(app.page, Page::Start) && !config_path.exists());

    // Submit preview & create vault.
    let preview = engine::run(
        &config_path,
        Job::PreviewSetup {
            root: vault_root.display().to_string(),
            backup_root: String::new(),
            budget: "20MB".into(),
            reserve: "1MB".into(),
        },
        |_, _| true,
    )
    .unwrap();
    let Report::Setup(plan) = preview else {
        panic!()
    };
    let created = engine::run(&config_path, Job::Create(Box::new(plan)), |_, _| true).unwrap();
    app.navigate(Page::Report(Box::new(created)));
    // Escape on already-created Setup receipt must NOT go back to Start.
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(app.page, Page::Report(_)));

    // Open Library and import a baseline copy for Verify & tall-list Tab walk.
    let loaded_text = fs::read_to_string(&config_path).unwrap();
    let loaded_cfg = modelprepper::vault::locate(
        &modelprepper::Config::parse(&loaded_text).unwrap(),
        &config_path,
    )
    .unwrap();
    let source = root.join("src_model");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("weights.bin"), b"tiny-weights").unwrap();
    for name in [
        "example/alpha",
        "example/beta",
        "example/gamma",
        "example/delta",
    ] {
        vault::import_baseline(&loaded_cfg, &source, name, &"a".repeat(40), "primary").unwrap();
    }
    let Report::Library(overview) = engine::run(&config_path, Job::Open, |_, _| true).unwrap()
    else {
        panic!()
    };
    let vault_id = overview.vault_id.clone();
    let volume_id = overview.volumes[0].volume_id.clone();
    app.in_vault = true;
    app.navigate(Page::Report(Box::new(Report::Library(overview))));

    // 2. Tall Library Tab walk keeps focused controls inside the 900px viewport.
    let _ = frame(&mut app, &ctx, 1160.);
    assert!(
        tab_until_focused(&mut app, &ctx, "Verify files on this disk", 45).is_some(),
        "Verify files on this disk button should be reachable and visible in tall Library"
    );
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    finish_job(&mut app, &ctx);
    assert!(
        matches!(&app.page, Page::Report(r) if matches!(r.as_ref(), Report::Verified(v) if v.matched)),
        "Verify via Enter should complete and report matched"
    );

    // 3. Navigate via Ctrl/Cmd+2 to Add model, Tab to Preview offline, Enter -> Report::Preview -> Escape.
    let mut out = ctx.run_ui(shortcut_input(Key::Num2), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(app.page, Page::Add));
    app.forms.source = "example/model".into();
    let _ = frame(&mut app, &ctx, 1160.);
    assert!(
        tab_until_focused(&mut app, &ctx, "Preview offline", 35).is_some(),
        "Preview offline should be reachable via Tab"
    );
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    finish_job(&mut app, &ctx);
    assert!(
        matches!(&app.page, Page::Report(r) if matches!(r.as_ref(), Report::Preview(_))),
        "Preview offline via Enter should open Report::Preview"
    );
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(app.page, Page::Add));

    // 4. Saved review -> Approve confirmation (Escape cancels; Enter on Back does not approve; Approve button opens).
    let inventory =
        modelprepper::Inventory::parse(include_str!("../../tests/fixtures/inventory.json"))
            .unwrap();
    let proposal = |decision: vault::Decision| vault::Proposal {
        schema_version: 1,
        plan_id: "c".repeat(64),
        decision,
        created_at: 100,
        observed_available_bytes: 1_000_000,
        decided_at: (decision != vault::Decision::Pending).then_some(200),
        policy_current: true,
        transfer_authorized: false,
        review: vault::SourceReview {
            schema_version: 1,
            domain: "modelprepper.source-review.v1".into(),
            vault_id: vault_id.clone(),
            volume_id: volume_id.clone(),
            volume_label: "primary".into(),
            policy_digest: "d".repeat(64),
            inventory: inventory.clone(),
            evidence: Vec::new(),
            terms_not_captured: Vec::new(),
            selected_files: inventory.files.clone(),
            excluded_files: Vec::new(),
            payload_bytes: 5504,
            min_free_bytes: loaded_cfg.storage.min_free_bytes,
            workspace_bytes: None,
            blockers: vec![modelprepper::plan::Blocker::TransferBackendUnqualified],
            files_profile: None,
            selection: Vec::new(),
        },
    };

    let pending_review = engine::Reviewed::for_test(
        &loaded_cfg,
        &loaded_text,
        proposal(vault::Decision::Pending),
    )
    .unwrap();
    app.navigate(Page::Report(Box::new(Report::Review(Box::new(
        pending_review,
    )))));
    let _ = frame(&mut app, &ctx, 1160.);
    assert!(
        tab_until_focused(&mut app, &ctx, "Approve...", 35).is_some(),
        "Approve... should be reachable via Tab"
    );
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(app.page, Page::Confirm(_, Operation::Approve)));

    // Pressing Enter without focusing Approve transfers (focus is cleared/elsewhere) must NOT submit approval.
    ctx.memory_mut(|m| m.request_focus(Id::NULL));
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(app.pending.is_none());
    assert!(matches!(app.page, Page::Confirm(_, Operation::Approve)));

    // Escape leaves Approve confirmation back to Report::Review without applying.
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(
        app.page,
        Page::Report(ref r) if matches!(r.as_ref(), Report::Review(_))
    ));

    // 5. Download confirmation -> Escape cancels -> Active fetch Closing::Ask dismissed via Escape -> Pause works.
    let approved_review = engine::Reviewed::for_test(
        &loaded_cfg,
        &loaded_text,
        proposal(vault::Decision::Approved),
    )
    .unwrap();
    app.navigate(Page::Confirm(Box::new(approved_review), Operation::Fetch));
    let _ = frame(&mut app, &ctx, 1160.);
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(
        app.page,
        Page::Report(ref r) if matches!(r.as_ref(), Report::Review(_))
    ));

    // Active download close confirmation: Escape dismisses Closing::Ask without pausing.
    let (_send, receive) = mpsc::sync_channel(1);
    let progress = transfer::Progress::default();
    app.pending = Some(Pending {
        receive,
        label: "Downloading or recovering a copy",
        download: Some(("example/model".into(), progress.clone())),
        files: None,
    });
    app.closing = Closing::Ask;
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert_eq!(app.closing, Closing::Open);
    assert!(progress.checkpoint(1, 2));

    // Tab to "Pause at next checkpoint and close" and activate via Enter.
    app.closing = Closing::Ask;
    let _ = frame(&mut app, &ctx, 1160.);
    assert!(
        tab_until_focused(&mut app, &ctx, "Pause at next checkpoint and close", 20).is_some(),
        "Pause button should be reachable in close confirmation"
    );
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(!progress.checkpoint(2, 2));
    assert_eq!(app.closing, Closing::Wait);
    app.pending = None;
    app.closing = Closing::Open;

    // 6. Escape cleanly leaves sub-forms (Disk, Backup, Tools, Restore) back to Library.
    for page in [
        Page::Disk(vault_id.clone()),
        Page::Backup(vault_id),
        Page::Tools,
        Page::Restore(restore::Input::for_test(
            "local-tools/sample",
            &"a".repeat(64),
        )),
    ] {
        app.navigate(page);
        let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
        out.textures_delta.clear();
        finish_job(&mut app, &ctx);
        assert!(matches!(
            app.page,
            Page::Report(ref r) if matches!(r.as_ref(), Report::Library(_))
        ));
    }
}

#[test]
fn error_advice_preserves_plain_prose_with_colons_and_covers_desktop_codes() {
    let prose = "Could not open C:\\model: access denied";
    assert_eq!(error_advice(prose), prose);
    for (code, needle) in [
        ("bundle_changed", "Verify"),
        ("invalid_backup_root", "empty backup folder"),
        ("invalid_setting", "supported setting"),
        ("invalid_size", "supported setting"),
        ("invalid_tool_folder", "ordinary local folder"),
        ("replica_changed", "Refresh Library"),
        ("settings_changed", "Refresh Library"),
        ("size_overflow", "exceed"),
        ("source_unverified", "original disk"),
        ("verification_inconsistent", "did not match"),
        ("worker_failed", "background worker"),
    ] {
        let msg = format!("{code}: detail");
        let advice = error_advice(&msg);
        assert!(
            advice.contains(needle) && !advice.contains(code),
            "{code}: {advice}"
        );
    }
}

#[test]
fn switch_vault_preserves_update_preview_and_cancels_poll_before_close() {
    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.forms.update_preview = false;
    let _ = frame(&mut app, &ctx, 1160.);
    assert!(
        tab_until_focused(&mut app, &ctx, "Switch vault", 20).is_some(),
        "Switch vault button should be reachable via Tab"
    );
    let mut out = ctx.run_ui(key_input(Key::Enter), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(!app.in_vault && app.opening);
    assert!(!app.forms.update_preview);

    // When a popup is open, Escape in content must not navigate away from Tools.
    app.in_vault = true;
    app.navigate(Page::Tools);
    Popup::open_id(&ctx, Id::unique("test_escape_popup"));
    let _ = frame(&mut app, &ctx, 1160.);
    Popup::open_id(&ctx, Id::unique("test_escape_popup"));
    let mut out = ctx.run_ui(key_input(Key::Escape), |ui| app.draw(ui));
    out.textures_delta.clear();
    assert!(matches!(app.page, Page::Tools));

    let (send, receive) = mpsc::sync_channel(1);
    app.pending = Some(Pending {
        receive,
        label: "Verifying files",
        download: None,
        files: None,
    });
    app.closing = Closing::Wait;
    send.send(Err(
        "verification_cancelled: Verification stopped safely.".into()
    ))
    .unwrap();
    let mut input = RawInput::default();
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(ViewportEvent::Close);
    let mut output = ctx.run_ui(input, |ui| app.poll(ui.ctx()));
    output.textures_delta.clear();
    assert!(app.pending.is_none());
    assert!(
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, ViewportCommand::Close))
    );
}

#[test]
fn desktop_retention_runner_pq_signature_and_locator_index_parity() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config_path = root.join("vault.toml");
    let vault_root = root.join("vault");

    let Report::Setup(plan) = engine::run(
        &config_path,
        Job::PreviewSetup {
            root: vault_root.display().to_string(),
            backup_root: String::new(),
            budget: "20MB".into(),
            reserve: "1MB".into(),
        },
        |_, _| true,
    )
    .unwrap() else {
        panic!("expected setup preview")
    };
    engine::run(&config_path, Job::Create(Box::new(plan)), |_, _| true).unwrap();
    let loaded_text = fs::read_to_string(&config_path).unwrap();
    let located = modelprepper::vault::locate(
        &modelprepper::Config::parse(&loaded_text).unwrap(),
        &config_path,
    )
    .unwrap();

    // 1. RetentionPreview honors persisted [retention] config (keep-all vs make-room).
    let Report::Retention(keep_all) =
        engine::run(&config_path, Job::RetentionPreview, |_, _| true).unwrap()
    else {
        panic!("expected retention report")
    };
    assert_eq!(keep_all.policy.mode, vault::RetentionMode::KeepAll);
    modelprepper::settings::set(&config_path, "retention", "make-room").unwrap();
    let Report::Retention(make_room) =
        engine::run(&config_path, Job::RetentionPreview, |_, _| true).unwrap()
    else {
        panic!("expected retention report")
    };
    assert_eq!(make_room.policy.mode, vault::RetentionMode::MakeRoom);

    // Import tiny model for runner and PQ signature verification.
    let src = root.join("tiny-model");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("model.gguf"), b"gguf-bytes").unwrap();
    let imported = vault::import_baseline(
        &located,
        &src,
        "example/parity-model",
        "0123456789abcdef0123456789abcdef01234567",
        "primary",
    )
    .unwrap();

    // 2. RunnerHandoff works and renders cleanly at 360px and 1160px.
    let Report::Runner(handoff) = engine::run(
        &config_path,
        Job::RunnerHandoff {
            plan: imported.plan_id.clone(),
            target: modelprepper::runner::RunnerTarget::Ollama,
        },
        |_, _| true,
    )
    .unwrap() else {
        panic!("expected runner report")
    };
    assert!(handoff.commands[0].contains("MOD=$(mktemp)"));
    assert!(!handoff.commands[0].contains("/tmp/Modelfile"));

    let ctx = Context::default();
    install(&ctx);
    let mut app = Desktop::new(false);
    app.in_vault = true;
    app.forms.config = config_path.display().to_string();
    app.navigate(Page::Report(Box::new(Report::Runner(handoff))));
    for width in [360., 1160.] {
        let labels = frame_height(&mut app, &ctx, width, 2400.);
        assert!(
            labels.iter().any(|s| s.contains("Run offline commands")),
            "{width}: {labels:?}"
        );
        assert!(
            labels.iter().any(|s| s.contains("Copy view-export")),
            "{width}: {labels:?}"
        );
    }

    // 3. VerifySignature accepts ML-DSA-65 under PqRequired and rejects Ed25519 under PqRequired.
    let ed_key = root.join("ed.key");
    let pq_key = root.join("pq.key");
    vault::keygen_with_algorithm(&ed_key, vault::SignatureAlgorithm::Ed25519).unwrap();
    let pq_gen = vault::keygen_with_algorithm(&pq_key, vault::SignatureAlgorithm::MlDsa65).unwrap();
    vault::sign_bundle(&located, &imported.plan_id, &ed_key).unwrap();
    let err = engine::run(
        &config_path,
        Job::VerifySignature {
            bundle: imported.path.clone(),
            expected_public_key: None,
            policy: vault::SignaturePolicy::PqRequired,
            trust_anchor: None,
        },
        |_, _| true,
    )
    .err()
    .expect("Ed25519 must be rejected under PqRequired");
    assert!(err.starts_with("signature_policy_rejected:"));

    vault::sign_bundle_with_options(&located, &imported.plan_id, &pq_key, true).unwrap();
    let Report::SignatureVerified(sig) = engine::run(
        &config_path,
        Job::VerifySignature {
            bundle: imported.path.clone(),
            expected_public_key: Some(pq_gen.public_key_hex),
            policy: vault::SignaturePolicy::PqRequired,
            trust_anchor: None,
        },
        |_, _| true,
    )
    .unwrap() else {
        panic!("expected signature verification report")
    };
    assert!(sig.post_quantum_verified);
    assert_eq!(sig.historical_verified_count, 1);
    app.navigate(Page::Report(Box::new(Report::SignatureVerified(sig))));
    let sig_labels = frame_height(&mut app, &ctx, 900., 1000.);
    assert!(
        sig_labels
            .iter()
            .any(|s| s.contains("Owner signature verified")),
        "{sig_labels:?}"
    );
    assert!(
        sig_labels.iter().any(|s| s.contains("1 of 1 verified")),
        "{sig_labels:?}"
    );

    // 4. VerifyLocatorIndex detects shared-origin false redundancy and renders cleanly.
    let index_path = root.join("locator-index.json");
    let zeros = "0".repeat(64);
    let index_json = format!(
        r#"{{
  "schema_version": 1,
  "locators": [
    {{
      "schema_version": 1,
      "source_id": "mirror-test",
      "repo_id": "example/parity-model",
      "revision": "0123456789abcdef0123456789abcdef01234567",
      "representation": "derivative",
      "upstream_origin": "https://origin.example/repo",
      "locator_uri": "https://mirror-a.example/model.gguf",
      "files": [{{
        "path": "model.gguf",
        "digest_kind": "sha256",
        "digest_value": "{zeros}",
        "size_bytes": 10
      }}]
    }},
    {{
      "schema_version": 1,
      "source_id": "mirror-test",
      "repo_id": "example/parity-model",
      "revision": "0123456789abcdef0123456789abcdef01234567",
      "representation": "derivative",
      "upstream_origin": "https://origin.example/repo",
      "locator_uri": "https://mirror-b.example/model.gguf",
      "files": [{{
        "path": "model.gguf",
        "digest_kind": "sha256",
        "digest_value": "{zeros}",
        "size_bytes": 10
      }}]
    }}
  ]
}}"#
    );
    fs::write(&index_path, index_json).unwrap();
    let Report::LocatorIndex(idx) = engine::run(
        &config_path,
        Job::VerifyLocatorIndex {
            index: index_path,
            plan: None,
        },
        |_, _| true,
    )
    .unwrap() else {
        panic!("expected locator index report")
    };
    assert_eq!(idx.nominal_locator_count, 2);
    app.navigate(Page::Report(Box::new(Report::LocatorIndex(idx))));
    let idx_labels = frame_height(&mut app, &ctx, 900., 1000.);
    assert!(
        idx_labels
            .iter()
            .any(|s| s.contains("Multi-locator recovery index")),
        "{idx_labels:?}"
    );

    // 5. error_advice covers new PQ signing codes without leaking raw codes.
    for (code, needle) in [
        ("signature_key_revoked", "revoked"),
        ("signature_policy_rejected", "verification policy"),
        ("signature_missing", "owner signature"),
        ("signature_invalid", "did not verify"),
        ("invalid_trust_anchor", "trust anchor"),
    ] {
        let raw = format!("{code}: internal");
        let advice = error_advice(&raw);
        assert!(
            advice.contains(needle) && !advice.contains(code),
            "{code}: {advice}"
        );
    }
}
