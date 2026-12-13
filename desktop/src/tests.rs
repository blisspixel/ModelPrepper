use super::*;

fn frame(app: &mut Desktop, context: &Context, width: f32) -> Vec<String> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 960.))),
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
