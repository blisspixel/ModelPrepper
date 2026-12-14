//! Explicit, copy-only preservation of a curated local folder.
use super::*;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Input {
    name: String,
    folder: String,
}

pub(super) fn form(ui: &mut Ui, input: &mut Input, submit: &mut Option<Job>) {
    section(ui, "OFFLINE USE");
    title(ui, "Keep tools offline");
    note(
        ui,
        "Save the installers and instructions you would need to run your models without internet access.",
    );
    card(ui, |ui| {
        let label = ui.label("Tool set name");
        ui.add(
            TextEdit::singleline(&mut input.name)
                .char_limit(96)
                .desired_width(f32::INFINITY)
                .hint_text("text-runtime-linux")
                .margin(vec2(10., 9.)),
        )
        .labelled_by(label.id);
        path_input(
            ui,
            "Prepared folder",
            &mut input.folder,
            "Select a folder outside the vault",
            Pick::Folder,
        );
        note(
            ui,
            "Include the runtime archive for your platform, dependencies, checksums, license and setup notes. Leave out credentials, private settings and unrelated files.",
        );
        note(
            ui,
            "Files are stored as data. Nothing is installed or run. Keep the original archives to preserve permissions and folder layout.",
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!input.name.is_empty() && !input.folder.is_empty(), |ui| {
            if action(ui, "Review files") {
                *submit = Some(Job::Tools {
                    name: input.name.clone(),
                    path: PathBuf::from(&input.folder),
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
            &format!("{} files, {}", r.files.len(), bytes(r.size_bytes)),
        );
        ui.separator();
        for file in &r.files {
            ui.add(Label::new(file).wrap());
        }
    });
    note(
        ui,
        "These are local files. Check their publisher and license separately. Saving them does not prove the tools will run.",
    );
    if r.saved {
        row(ui, "Plan", &r.plan_id);
        note(
            ui,
            "Test a restore offline with a task you need. Keep your original folder until you have checked the result.",
        );
        if action(ui, "View library") {
            *submit = Some(Job::Open);
        }
    } else {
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
