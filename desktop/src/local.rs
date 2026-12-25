//! Inspect an existing folder against a pinned review before offering a copy.
use crate::{
    details::pages,
    engine::{LocalCheck, Reviewed},
    style::{Pick, action, bytes, card, note, path_input, row, title, warning},
};
use eframe::egui::Ui;
use modelprepper::vault;
use std::path::Path;

pub(super) fn start(ui: &mut Ui, review: &Reviewed, path: &mut String) -> bool {
    title(ui, "Check a local folder");
    let r = &review.review;
    card(ui, |ui| {
        ui.strong(&r.inventory.source.repo_id);
        row(ui, "Saved commit", &r.inventory.source.resolved_revision);
        row(ui, "Plan", &review.plan_id);
        note(
            ui,
            "Compare files with the saved publisher hashes offline. This step reads the folder without copying or removing anything.",
        );
    });
    if let Some(reason) = review.check_local_hold() {
        warning(ui, reason);
        return false;
    }
    source_form(ui, path)
}

fn source_form(ui: &mut Ui, path: &mut String) -> bool {
    let mut submit = false;
    card(ui, |ui| {
        path_input(ui, "Model folder", path, "Full folder path", Pick::Folder);
        note(
            ui,
            "Use the original folder layout. Keep the source outside the catalog and every managed volume.",
        );
        let trimmed = path.trim();
        if Path::new(trimmed).is_absolute() {
            submit = action(ui, "Check files offline");
        } else if !trimmed.is_empty() {
            warning(ui, "Enter a full path, including the drive or root folder.");
        }
    });
    submit
}

fn result_label(status: &str, excluded: bool) -> &str {
    match status {
        "match" => "Matched",
        "missing" if excluded => "Optional, absent",
        "missing" => "Missing",
        "hash_mismatch" => "Hash differs",
        "size_mismatch" => "Size differs",
        "untrusted_code_excluded" => "Code skipped",
        "not_selected" => "Excluded",
        "extra" => "Extra, skipped",
        other => other,
    }
}

pub(super) fn confirm(ui: &mut Ui, check: &LocalCheck) -> bool {
    let p = &check.reviewed;
    let report = &check.verification;
    let hold = check.copy_hold();
    title(ui, "Local file check");
    card(ui, |ui| {
        ui.strong(&report.repo_id);
        row(ui, "Commit", &report.resolved_revision);
        row(ui, "Plan", &p.plan_id);
        row(ui, "Source folder", &check.source.display().to_string());
        row(ui, "Matching files", &report.selected.len().to_string());
        row(ui, "Matching size", &bytes(check.size_bytes));
        if let Some(reason) = hold {
            warning(ui, reason);
        }
        if !report.ok {
            // Surface a failure even if it falls on a later page. Optional
            // absent files are listed as exclusions by the core verifier.
            if let Some(file) = report.files.iter().find(|file| {
                !matches!(file.status, "match" | "extra")
                    && report.excluded.binary_search(&file.path).is_err()
            }) {
                row(ui, result_label(file.status, false), &file.path);
            }
            note(
                ui,
                "Check the folder and commit, then run the check again. Nothing has been copied.",
            );
        }
    });
    ui.push_id((&p.plan_id, &check.source), |ui| {
        pages(ui, "File results", &report.files, |ui, file| {
            let excluded = report.excluded.binary_search(&file.path).is_ok();
            row(ui, result_label(file.status, excluded), &file.path);
        });
    });
    if hold.is_some() || !report.ok {
        return false;
    }
    card(ui, |ui| {
        ui.strong("Copy matching files");
        row(ui, "Destination disk", &p.review.volume_label);
        row(ui, "Disk ID", &p.review.volume_id);
        row(ui, "Vault folder", &p.destination.display().to_string());
        row(ui, "License", &p.review.inventory.license.license_id);
        note(
            ui,
            "Only matched files go into the vault. The originals stay in place. This local copy gives no permission to download.",
        );
    });
    action(ui, "Copy into vault")
}

pub(super) fn receipt(ui: &mut Ui, adopted: &vault::Adoption) {
    title(ui, "Local copy recorded");
    card(ui, |ui| {
        ui.strong(&adopted.repo_id);
        row(ui, "Commit", &adopted.resolved_revision);
        row(ui, "Saved folder", &adopted.path.display().to_string());
        row(ui, "Source", adopted.provenance);
        row(ui, "Files kept", &adopted.file_count.to_string());
        row(ui, "Total size", &bytes(adopted.size_bytes));
        row(ui, "License", &adopted.license_id);
        if !adopted.moved {
            note(ui, "Your original files remain in place.");
        }
        note(
            ui,
            "The vault verified a local copy against publisher hashes. Running the model offline still needs a separate test.",
        );
    });
    ui.push_id(&adopted.path, |ui| {
        pages(ui, "Excluded paths", &adopted.excluded, |ui, path| {
            ui.label(path);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Pos2, RawInput, Rect, Shape, vec2};

    fn render(width: f32, draw: impl Fn(&mut Ui)) -> Vec<String> {
        let ctx = Context::default();
        crate::style::install(&ctx);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, draw);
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
    fn check_requires_full_path_and_never_submits_on_render() {
        let dir = tempfile::tempdir().unwrap();
        for width in [360., 960.] {
            for path in [Path::new("relative/model"), dir.path()] {
                let labels = render(width, |ui| {
                    assert!(!source_form(ui, &mut path.display().to_string()));
                });
                assert_eq!(
                    labels.iter().any(|s| s == "Check files offline"),
                    path.is_absolute()
                );
                assert!(!labels.iter().any(|s| s == "Copy into vault"));
            }
        }
    }

    #[test]
    fn compact_receipt_shows_provenance_and_preserves_the_runtime_boundary() {
        let adopted = vault::Adoption {
            schema_version: 1,
            status: "adopted",
            repo_id: "example/model".into(),
            resolved_revision: "a".repeat(40),
            provenance: vault::PROVENANCE_LOCAL_UPSTREAM,
            path: "models/preserved/example/model".into(),
            moved: false,
            file_count: 3,
            size_bytes: 1024,
            license_id: "mit".into(),
            excluded: vec!["model.bin".into()],
            deduplicated_files: 0,
            deduplicated_bytes: 0,
        };
        let labels = render(360., |ui| receipt(ui, &adopted));
        for text in [
            adopted.provenance,
            "model.bin",
            "separate test",
            "remain in place",
        ] {
            assert!(labels.iter().any(|s| s.contains(text)), "{labels:?}");
        }
        assert_ne!(
            result_label("missing", true),
            result_label("missing", false)
        );
    }
}
