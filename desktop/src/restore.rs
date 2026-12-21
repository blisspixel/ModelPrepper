//! Restore a local tool kit as data in a fresh folder. Only the worker reads files.
use super::*;
use std::path::Path;

pub(super) struct Input {
    repo: String,
    plan: String,
    parent: String,
}

#[cfg(test)]
impl Input {
    pub(super) fn for_test(repo: &str, plan: &str) -> Self {
        Self {
            repo: repo.into(),
            plan: plan.into(),
            parent: String::new(),
        }
    }
}

pub(super) fn is_tool(repo: &str, provenance: &str) -> bool {
    provenance == vault::PROVENANCE_LOCAL_BASELINE && repo.starts_with("local-tools/")
}

pub(super) fn offer(ui: &mut Ui, repo: &str, plan: &str, go: &mut Option<Proceed>) {
    let response = ui
        .button("Restore tools")
        .on_hover_text(format!("Copy {repo} into a new folder outside the vault"));
    response.widget_info(|| {
        WidgetInfo::labeled(
            Role::Button,
            ui.is_enabled(),
            format!("Restore tools: {repo}"),
        )
    });
    if response.clicked() {
        *go = Some(Proceed::Restore(Input {
            repo: repo.into(),
            plan: plan.into(),
            parent: String::new(),
        }));
    }
}

pub(super) fn form(ui: &mut Ui, input: &mut Input, submit: &mut Option<Job>) {
    section(ui, "OFFLINE USE");
    title(ui, "Restore tools");
    card(ui, |ui| {
        row(ui, "Saved tools", &input.repo);
        note(
            ui,
            "Choose an existing folder outside the catalog, downloads folder and vault volumes. ModelPrepper will create a new folder inside it.",
        );
        path_input(
            ui,
            "Parent folder",
            &mut input.parent,
            "Choose an existing folder",
            Pick::Folder,
        );
        let trimmed_parent = input.parent.trim();
        let parent = Path::new(trimmed_parent);
        if !trimmed_parent.is_empty() && !parent.is_absolute() {
            warning(ui, "Enter the full path or choose Browse.");
        }
        note(
            ui,
            "Review the exact location and files before copying. Nothing will be installed or run.",
        );
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(parent.is_absolute(), |ui| {
                if action(ui, "Review restore") {
                    *submit = Some(Job::RestoreTools {
                        plan: input.plan.clone(),
                        parent: parent.to_path_buf(),
                        confirm: None,
                    });
                }
            });
            if ui.button("Back to library").clicked() {
                *submit = Some(Job::Open);
            }
        });
    });
}

pub(super) fn show(
    ui: &mut Ui,
    report: &vault::ToolRestore,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    section(ui, "OFFLINE USE");
    title(
        ui,
        if report.restored {
            "Tool files restored"
        } else {
            "Review restore"
        },
    );
    card(ui, |ui| {
        ui.label(
            RichText::new(&report.repo_id)
                .family(emphasis())
                .size(17.)
                .strong(),
        );
        row(ui, "From vault", &report.source.display().to_string());
        row(ui, "New folder", &report.destination.display().to_string());
        row(ui, "Total size", &bytes(report.size_bytes));
        if report.restored {
            note(
                ui,
                "The original stays in your vault. Nothing was installed or run. Check the source and signatures before using these files.",
            );
        } else {
            note(
                ui,
                "No files copied yet. This creates a new folder and leaves the vault copy in place. Existing files will not be overwritten.",
            );
            note(
                ui,
                "These files came from a local folder. ModelPrepper does not verify their publisher, install them or run them.",
            );
        }
        ui.separator();
        ui.push_id(&report.preview, |ui| {
            details::pages(ui, "Files", &report.files, |ui, file| {
                ui.add(Label::new(file).wrap());
            });
        });
    });
    if report.restored {
        if action(ui, "View library") {
            *submit = Some(Job::Open);
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            if action(ui, "Create folder and copy files") {
                *submit = Some(Job::RestoreTools {
                    plan: report.plan_id.clone(),
                    parent: report.parent.clone(),
                    confirm: Some(report.preview.clone()),
                });
            }
            if ui.button("Change folder").clicked() {
                *go = Some(Proceed::Restore(Input {
                    repo: report.repo_id.clone(),
                    plan: report.plan_id.clone(),
                    parent: report.parent.display().to_string(),
                }));
            }
            if ui.button("Cancel").clicked() {
                *submit = Some(Job::Open);
            }
        });
    }
}
