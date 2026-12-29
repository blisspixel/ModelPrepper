//! Explicit, copy-only preservation of a curated local folder.
use super::*;
use modelprepper::tool_guide::{GUIDES, Guide};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Input {
    name: String,
    folder: String,
}

fn valid_name(name: &str) -> bool {
    let repo = format!("local-tools/{name}");
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && modelprepper::validation::normalize_repo(&repo)
            .as_deref()
            .ok()
            == Some(repo.as_str())
        && modelprepper::validation::validate_file_path(name).is_ok()
}

fn guide_details(ui: &mut Ui, guide: &Guide) {
    ui.strong("Files to keep");
    for &file in guide.files {
        ui.horizontal_top(|ui| {
            ui.label("•");
            ui.add(Label::new(file).wrap());
        });
    }
    row(ui, "Offline test", guide.test);
    row(ui, "Fallback", guide.fallback);
    ui.horizontal_wrapped(|ui| {
        ui.strong("Sources");
        if ui.small_button("Copy addresses").clicked() {
            ui.ctx().copy_text(guide.sources.join("\n"));
        }
    });
    for &source in guide.sources {
        ui.add(Label::new(source).wrap().selectable(true));
    }
}

fn guides(ui: &mut Ui) {
    let response = ui.collapsing("What should I save?", |ui| {
        note(ui, "Keep original archives intact to preserve permissions and links. A web installer may still need a connection.");
        for guide in GUIDES {
            CollapsingHeader::new(guide.title)
                .id_salt(("tool_guide", guide.id))
                .wrap_mode(TextWrapMode::Wrap)
                .show(ui, |ui| guide_details(ui, guide));
        }
    });
    if response.body_response.is_none() {
        note(
            ui,
            "Running models, agents, coding, document search, transcription, vision, model changes and recovery",
        );
    }
}

pub(super) fn form(ui: &mut Ui, input: &mut Input, submit: &mut Option<Job>) {
    section(ui, "OFFLINE USE");
    title(ui, "Keep tools offline");
    note(
        ui,
        "Pick one task you want to repeat without internet access. Gather the software, setup notes and a small test in one folder.",
    );
    let mut ready = false;
    card(ui, |ui| {
        guides(ui);
        ui.separator();
        let label = ui.strong("Tool set name");
        ui.add(
            TextEdit::singleline(&mut input.name)
                .char_limit(97)
                .desired_width(f32::INFINITY)
                .hint_text("transcription-linux-x64")
                .margin(vec2(10., 9.)),
        )
        .labelled_by(label.id);
        let name_trimmed = input.name.trim();
        let name_ok = valid_name(name_trimmed);
        if !name_trimmed.is_empty() && !name_ok {
            warning(
                ui,
                "Start with a letter or digit. Use up to 96 ASCII letters, digits, dots, hyphens or underscores. Try transcription-linux-x64.",
            );
        }
        path_input(
            ui,
            "Prepared folder",
            &mut input.folder,
            "Select a folder outside the vault",
            Pick::Folder,
        );
        note(
            ui,
            "Choose a dedicated folder outside your vault and ModelPrepper downloads folder. Remove passwords, keys and private files.",
        );
        let folder_trimmed = input.folder.trim();
        let folder_abs = !folder_trimmed.is_empty() && Path::new(folder_trimmed).is_absolute();
        if !folder_trimmed.is_empty() && !folder_abs {
            warning(ui, "Choose a dedicated folder using its full path.");
        }
        note(
            ui,
            "The review lists and hashes every file. Nothing is copied until you confirm.",
        );
        ready = name_ok && folder_abs;
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(ready, |ui| {
            if action(ui, "Review files") {
                *submit = Some(Job::Tools {
                    name: input.name.trim().to_owned(),
                    path: PathBuf::from(input.folder.trim()),
                    confirm: None,
                });
            }
        });
        if ui.button("Back to library").clicked() {
            *submit = Some(Job::Open);
        }
    });
}

pub(super) fn show(
    ui: &mut Ui,
    r: &vault::ToolReceipt,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    section(ui, "OFFLINE USE");
    title(
        ui,
        if r.saved {
            "Tool files saved"
        } else {
            "Review tool files"
        },
    );
    card(ui, |ui| {
        row(ui, "Name", &r.repo_id);
        row(ui, "Source", &r.source.display().to_string());
        row(ui, "Destination", &r.destination.display().to_string());
        row(
            ui,
            "Total",
            &format!(
                "{} {}, {}",
                r.files.len(),
                if r.files.len() == 1 { "file" } else { "files" },
                bytes(r.size_bytes)
            ),
        );
        if r.saved {
            row(ui, "Plan", &r.plan_id);
        } else {
            note(
                ui,
                "Check the full list for private or unrelated files. Copying saves every listed file, including scripts. Nothing is installed or run.",
            );
        }
    });
    let files = |ui: &mut Ui| {
        ui.push_id(("tools", &r.preview, r.saved), |ui| {
            details::pages(ui, "Files", &r.files, |ui, file| {
                ui.add(Label::new(file).wrap());
            });
        });
    };
    if r.saved {
        card(ui, |ui| {
            section(ui, "TRY A RESTORE");
            ui.label("In Library, choose Restore tools on the original copy of this set. Select an existing parent folder, then choose Review restore.");
            note(
                ui,
                "Keep the source folder. Check the publisher before installing anything. Test the restored tools with your model offline and compare the result with your example.",
            );
            ui.collapsing("Saved files", files);
        });
        if action(ui, "View library") {
            *submit = Some(Job::Open);
        }
    } else {
        card(ui, |ui| {
            files(ui);
            ui.separator();
            ui.strong("Anything missing?");
            note(
                ui,
                "Check for the full installer, dependencies, license, publisher checksums, setup notes and a test with an expected result. ModelPrepper cannot confirm the source or completeness.",
            );
            note(
                ui,
                "To change the list, edit the source folder, then choose Back to edit and review it again.",
            );
        });
        ui.horizontal_wrapped(|ui| {
            if action(ui, "Copy listed files") {
                *submit = Some(Job::Tools {
                    path: r.source.clone(),
                    name: r.repo_id.trim_start_matches("local-tools/").into(),
                    confirm: Some(r.preview.clone()),
                });
            }
            if ui.button("Back to edit").clicked() {
                *go = Some(Proceed::Tools);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn compact_guides_show_offline_steps_and_plain_source_addresses() {
        let ctx = Context::default();
        install(&ctx);
        for guide in GUIDES {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 3200.))),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| guide_details(ui, guide));
            frame.textures_delta.clear();
            assert!(
                !frame
                    .platform_output
                    .commands
                    .iter()
                    .any(|command| matches!(command, OutputCommand::OpenUrl(_)))
            );
            let labels: Vec<_> = frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            for expected in guide.files.iter().chain(guide.sources).copied().chain([
                guide.test,
                guide.fallback,
                "Copy addresses",
            ]) {
                assert!(
                    labels.contains(&expected),
                    "missing {expected} for {}",
                    guide.id
                );
            }
        }
    }

    #[test]
    fn name_feedback_catches_invalid_and_reserved_names() {
        assert!(valid_name("transcription-linux-x64"));
        assert!(valid_name(&"a".repeat(96)));
        assert!(!valid_name(&"a".repeat(97)));
        for name in ["", "two words", "aux", "tool/", ".cache", "x..y", "_test"] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn compact_review_and_receipt_offer_distinct_next_steps() {
        let ctx = Context::default();
        install(&ctx);
        for saved in [false, true] {
            let receipt = vault::ToolReceipt {
                preview: "a".repeat(64),
                saved,
                plan_id: "b".repeat(64),
                repo_id: "local-tools/transcription-linux-x64".into(),
                source: "tools".into(),
                destination: "vault".into(),
                size_bytes: 1024,
                files: (1..=20).map(|i| format!("part-{i}.zip")).collect(),
                provenance: "local",
                transfer_authorized: false,
            };
            let mut submit = None;
            let mut go = None;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 2600.))),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| show(ui, &receipt, &mut submit, &mut go));
            frame.textures_delta.clear();
            let has = |text: &str| {
                frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains(text))
            })
            };
            assert_eq!(has("Restore tools"), saved);
            assert_eq!(has("View library"), saved);
            assert_eq!(has("Copy listed files"), !saved);
            assert_eq!(has("Anything missing?"), !saved);
            assert_eq!(has("Page 1 of 2"), !saved);
            assert!(submit.is_none() && go.is_none());
        }
    }

    #[test]
    fn tool_review_rechecks_bytes_and_preserves_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("config.toml");
        vault::setup(
            &path,
            Some(&root.join("offline")),
            Some("2MB"),
            Some("1MB"),
            true,
        )
        .unwrap();
        let source = root.join("tools");
        fs::create_dir(&source).unwrap();
        let archive = source.join("runtime.zip");
        fs::write(&archive, b"fixture").unwrap();
        let run = |confirm| {
            engine::run(
                &path,
                Job::Tools {
                    path: source.clone(),
                    name: "test".into(),
                    confirm,
                },
                |_, _| true,
            )
        };
        let Report::Tools(review) = run(None).unwrap() else {
            panic!()
        };
        assert!(!review.saved && !review.destination.exists());
        fs::write(&archive, b"changed").unwrap();
        assert!(run(Some(review.preview.clone())).is_err());
        assert!(!review.destination.exists());
        fs::write(&archive, b"fixture").unwrap();
        let Report::Tools(copy) = run(Some(review.preview)).unwrap() else {
            panic!()
        };
        assert!(copy.saved && !copy.transfer_authorized);
        assert_eq!(
            fs::read(copy.destination.join("runtime.zip")).unwrap(),
            b"fixture"
        );
        assert_eq!(fs::read(&archive).unwrap(), b"fixture");
    }
}
