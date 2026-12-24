//! Opt-in, offline GGUF inspection. Only fixed explanations, recorded paths and
//! digests belong here. Embedded templates stay in the files.
use crate::{
    details::pages,
    engine::Job,
    style::{action, card, note, row, section, title, warning},
};
use eframe::egui::{Id, TextEdit, Ui};
use modelprepper::vault::{GgufInspection, SealedVerification};
use std::path::Path;

fn reference(input: &str) -> Result<Option<String>, &'static str> {
    if input.is_empty() {
        return Ok(None);
    }
    let digest = input.to_ascii_lowercase();
    modelprepper::validation::validate_hex(&digest, 64)
        .map_err(|_| "Enter exactly 64 hexadecimal characters or clear the field.")?;
    Ok(Some(digest))
}

fn reference_id(plan: &str, volume: &str, bundle: &Path) -> Id {
    Id::unique(("gguf_reference", plan, volume, bundle))
}

pub(super) fn offer(ui: &mut Ui, v: &SealedVerification, submit: &mut Option<Job>) {
    if !v.matched
        || v.action != "verified"
        || !v.files.iter().any(|file| {
            file.path
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gguf"))
        })
    {
        return;
    }
    card(ui, |ui| {
        section(ui, "OPTIONAL GGUF INSPECTION");
        let Some(bundle) = &v.bundle_path else {
            note(
                ui,
                "Inspection requires a bundle manifest. Verify a copy that includes one.",
            );
            return;
        };
        request(ui, &v.plan_id, &v.volume_label, bundle, submit);
    });
}

fn request(ui: &mut Ui, plan: &str, volume: &str, bundle: &Path, submit: &mut Option<Job>) {
    note(
        ui,
        "Check the file layout and hash embedded chat templates offline. This reads up to 16 GGUF files without running the model.",
    );
    let label = ui.label("Reference template SHA-256 (optional)").id;
    note(
        ui,
        "Use a hash from a template you reviewed separately. Leave this blank to skip comparison.",
    );
    let id = reference_id(plan, volume, bundle);
    let mut input = ui
        .ctx()
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_default();
    // Allow one excess character so an overlong paste cannot become valid.
    if ui
        .add(
            TextEdit::singleline(&mut input)
                .id(id.with("field"))
                .char_limit(65)
                .desired_width(f32::INFINITY)
                .hint_text("64 hexadecimal characters"),
        )
        .labelled_by(label)
        .changed()
    {
        ui.ctx().data_mut(|d| d.insert_temp(id, input.clone()));
    }
    let parsed = reference(&input);
    if let Err(message) = parsed {
        warning(ui, message);
    }
    if ui
        .add_enabled_ui(parsed.is_ok(), |ui| action(ui, "Inspect GGUF"))
        .inner
        && let Ok(reference) = parsed
    {
        *submit = Some(Job::Inspect {
            bundle: bundle.to_owned(),
            plan: plan.to_owned(),
            reference,
        });
    }
}

fn next_step(reason: &str) -> &'static str {
    match reason {
        "layout_checked" => "Review the template and runtime separately before using the model.",
        "reference_without_template" => {
            "No embedded template was found. Check which template your runtime will use."
        }
        "partial_coverage" | "all_skipped" => {
            "Check the skipped files below. A skipped file has no inspection result."
        }
        "no_gguf" => "Verify a copy that includes GGUF files.",
        "unsupported_files" => {
            "Check unsupported files with a reader that understands their layout."
        }
        _ => {
            "Review the findings below against the publisher's files and your trusted template before use."
        }
    }
}

fn finding(reason: &str) -> &'static str {
    match reason {
        "layout_checked" | "template_differs" => "Layout checked",
        "file_limit" => "Skipped after the 16-file limit",
        "file_unavailable" => "Skipped because the file could not be opened",
        "size_changed" => "Skipped because the size changed. Verify this copy again.",
        "unsafe_path" | "not_regular" => {
            "Skipped because the path or file type could not be verified"
        }
        "unsupported_named_templates" => "Multiple or named templates are unsupported",
        "unsupported_limit" => "Exceeds inspection limits",
        "unsupported_version" | "unsupported_format" => {
            "Unsupported format. This check reads little-endian GGUF v3."
        }
        "unsupported_rank" | "unsupported_tensor_type" => "Unsupported tensor layout",
        "unsupported_no_tensors" => "Files without tensors are unsupported",
        "unsupported_metadata_type" | "unsupported_nested_array" => "Unsupported metadata layout",
        "invalid_tensor" => "Invalid tensor description",
        "invalid_metadata" => "Invalid metadata",
        "invalid_alignment" => "Invalid data alignment",
        "overlapping_tensors" => "Tensor ranges overlap",
        "nonzero_padding" => "Unexpected data in padding",
        "unexplained_bytes" => "Extra bytes outside the expected layout",
        "truncated" => "File ends before the expected data",
        "read_failed" => "Read failed. Check the disk and verify the copy again.",
        _ => "Layout could not be confirmed",
    }
}

fn comparison(result: &str) -> &'static str {
    match result {
        "matches" => "Matches the reference",
        "differs" => "Differs from the reference. Review the change before use.",
        "no_reference" => "No reference supplied",
        "absent" => "No embedded template",
        _ => "Comparison unavailable",
    }
}

pub(super) fn show(ui: &mut Ui, report: &GgufInspection) {
    section(ui, "OFFLINE INSPECTION");
    title(ui, "GGUF files");
    card(ui, |ui| {
        let guidance = next_step(report.reason);
        if report.status == "inspected" {
            ui.strong("Layout checked");
            note(ui, guidance);
        } else {
            ui.strong(match report.status {
                "unsupported" => "Unsupported layout",
                "not_inspected" => "No files inspected",
                _ => "Review needed",
            });
            warning(ui, guidance);
        }
        row(
            ui,
            "Coverage",
            &format!("{} selected, {} skipped", report.selected, report.skipped),
        );
        row(ui, "Bundle", &report.bundle_id);
        if let Some(hash) = &report.reference_sha256 {
            row(ui, "Reference SHA-256", hash);
        }
        note(
            ui,
            "This check does not verify file integrity or establish that a model is safe to run. A template difference alone does not imply harm.",
        );
    });
    ui.push_id(
        ("gguf_files", &report.bundle_id, &report.reference_sha256),
        |ui| {
            pages(ui, "File results", &report.files, |ui, file| {
                card(ui, |ui| {
                    ui.add(eframe::egui::Label::new(&file.path).wrap());
                    row(ui, "Structure", finding(file.reason));
                    row(ui, "Chat template", comparison(file.template_comparison));
                    if let Some(hash) = &file.template_sha256 {
                        row(ui, "Template SHA-256", hash);
                    }
                });
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Pos2, RawInput, Rect, Shape, vec2};

    #[test]
    fn invalid_reference_never_falls_back_to_skipping_comparison() {
        assert_eq!(reference(""), Ok(None));
        assert_eq!(reference(&"AB".repeat(32)), Ok(Some("ab".repeat(32))));
        for input in [" ".into(), "0".repeat(63), "f".repeat(65), "z".repeat(64)] {
            assert!(reference(&input).is_err());
        }
    }

    #[test]
    fn form_is_opt_in_and_draft_stays_with_the_exact_copy() {
        let ctx = Context::default();
        crate::style::install(&ctx);
        let path = Path::new("vault/model");
        let id = reference_id("plan", "original", path);
        ctx.data_mut(|d| d.insert_temp(id, "a".repeat(64)));
        let mut submit = None;
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            request(ui, "plan", "original", path, &mut submit);
        });
        frame.textures_delta.clear();
        assert!(submit.is_none());
        for other in [
            reference_id("other", "original", path),
            reference_id("plan", "backup", path),
            reference_id("plan", "original", Path::new("other/model")),
        ] {
            assert!(ctx.data(|d| d.get_temp::<String>(other)).is_none());
        }
    }

    #[test]
    fn compact_report_distinguishes_a_template_difference_from_a_skipped_file() {
        use modelprepper::vault::GgufFile;
        let report = GgufInspection {
            schema_version: 1,
            bundle_id: "a".repeat(64),
            status: "review_needed",
            reason: "partial_coverage",
            reference_sha256: Some("b".repeat(64)),
            selected: 2,
            skipped: 1,
            files: vec![
                GgufFile {
                    path: "first.gguf".into(),
                    status: "review_needed",
                    reason: "template_differs",
                    template_sha256: Some("c".repeat(64)),
                    template_comparison: "differs",
                },
                GgufFile {
                    path: "second.gguf".into(),
                    status: "not_inspected",
                    reason: "file_unavailable",
                    template_sha256: None,
                    template_comparison: "unavailable",
                },
            ],
            integrity: "not_checked",
            template_findings: Vec::new(),
            network_contact: false,
            runtime_authorized: false,
            transfer_authorized: false,
            vault_mutated: false,
        };
        let ctx = Context::default();
        crate::style::install(&ctx);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 2200.))),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| show(ui, &report));
        frame.textures_delta.clear();
        let labels: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        for expected in [
            "Review needed",
            "2 selected, 1 skipped",
            "Layout checked",
            comparison("differs"),
            finding("file_unavailable"),
            "Comparison unavailable",
        ] {
            assert!(labels.contains(&expected), "{labels:?}");
        }
    }
}
