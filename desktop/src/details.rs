//! Saved decisions and fresh disk checks are separate observations.
use crate::style::{bytes, card, note, row, title, warning};
use eframe::egui::{Button, Ui};
use modelprepper::{
    inventory::EvidenceStatus,
    plan::Blocker,
    vault::{Decision, Proposal, SealedVerification},
};

const PAGE_SIZE: usize = 12;

fn pages<T>(ui: &mut Ui, name: &str, items: &[T], mut render: impl FnMut(&mut Ui, &T)) {
    if items.is_empty() {
        return;
    }
    ui.strong(format!("{name} ({})", items.len()));
    let id = ui.make_persistent_id(name);
    let last = (items.len() - 1) / PAGE_SIZE;
    let mut page = ui
        .ctx()
        .data(|d| d.get_temp::<usize>(id))
        .unwrap_or(0)
        .min(last);
    if last > 0 {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(page > 0, Button::new("Previous")).clicked() {
                page -= 1;
            }
            ui.label(format!("Page {} of {}", page + 1, last + 1));
            if ui.add_enabled(page < last, Button::new("Next")).clicked() {
                page += 1;
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(id, page));
    }
    for item in items.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE) {
        render(ui, item);
    }
}

fn guidance(blocker: Blocker) -> Option<&'static str> {
    use Blocker::*;
    Some(match blocker {
        // Kept in the saved document for plan identity. See vault::grant.
        TransferBackendUnqualified => return None,
        LocalInventoryUntrusted => "Request a publisher review to confirm the file list.",
        IncompleteInventory => "The file list is incomplete. Request a fresh review.",
        UnsupportedLayout => "Choose a release with a supported file layout.",
        AccessRestricted => "Access is restricted. Choose a publicly available release.",
        LicenseNeedsReview => "Check the publisher's license and notices before proceeding.",
        LicenseNotAllowed => "This license falls outside your vault policy.",
        MissingRequiredRole => "Choose a complete release. A required file type is missing.",
        RequiredFileExcluded => "This selection excludes a required file. Review the file profile.",
        MissingUpstreamHash => "A file lacks a publisher hash. Choose another revision.",
        RevisionTooLarge => "The selection exceeds the storage limit. Try a smaller copy.",
        TransferBudgetExceeded => "The selection exceeds the weekly limit. Try a smaller copy.",
        InsufficientSpace => "Free up space while keeping the disk reserve, then review again.",
        AmbiguousGgufSelection => "Several GGUF files are available. Name the one to keep.",
        MissingGgufSelection => "Name the GGUF file to keep.",
        UnknownGgufSelection => "Check the GGUF path against the publisher's file list.",
        IncompleteGgufSet => "A GGUF shard is missing. Choose a complete set.",
    })
}

pub fn review(ui: &mut Ui, p: &Proposal) {
    let r = &p.review;
    let source = &r.inventory.source;
    let license = &r.inventory.license;
    title(ui, "Source review");
    card(ui, |ui| {
        ui.strong(&source.repo_id);
        row(ui, "Commit", &source.resolved_revision);
        row(ui, "Plan", &p.plan_id);
        row(ui, "Destination", &r.volume_label);
        row(ui, "Selected files", &bytes(r.payload_bytes));
        row(ui, "Keep free", &bytes(r.min_free_bytes));
        note(
            ui,
            "Temporary space is extra. This review does not verify a local copy.",
        );
    });
    card(ui, |ui| {
        let decision = match p.decision {
            Decision::Pending => "Awaiting a decision",
            Decision::Approved => "Approval recorded",
            Decision::Rejected => "Rejected",
        };
        row(ui, "Saved decision", decision);
        if p.decision == Decision::Approved {
            note(ui, "The transfer grant may have expired or changed.");
        }
        if !p.policy_current {
            warning(ui, "Vault policy has changed. Request a new review.");
        }
        for reason in r.blockers.iter().copied().filter_map(guidance) {
            warning(ui, reason);
        }
        let evidence = match license.status {
            EvidenceStatus::Matched => "License text matched",
            EvidenceStatus::Unreviewed => "Unreviewed",
            EvidenceStatus::Conflicting => "Conflicting evidence",
            EvidenceStatus::NoticePresent => "Notice requires review",
        };
        row(ui, "License", &license.license_id);
        row(ui, "Evidence", evidence);
        ui.push_id(("terms", &p.plan_id), |ui| {
            pages(
                ui,
                "Terms without saved text",
                &r.terms_not_captured,
                |ui, term| {
                    row(ui, &term.reason, &term.path);
                },
            );
        });
    });
    ui.push_id(&p.plan_id, |ui| {
        card(ui, |ui| {
            if r.selected_files.is_empty() {
                note(ui, "No files selected.");
            }
            pages(ui, "Files to keep", &r.selected_files, |ui, file| {
                row(ui, &bytes(file.size_bytes), &file.path);
            });
            pages(ui, "Excluded files", &r.excluded_files, |ui, path| {
                ui.label(path);
            });
        });
    });
}

pub fn verified(ui: &mut Ui, v: &SealedVerification) {
    title(ui, "File verification");
    card(ui, |ui| {
        ui.strong(&v.repo_id);
        row(ui, "Location", &v.volume_label);
        row(ui, "Disk state", v.volume_state);
        row(ui, "Source", &v.provenance);
        row(ui, "Commit", &v.resolved_revision);
        row(ui, "Plan", &v.plan_id);
        if v.action == "offline" {
            warning(
                ui,
                "No files checked. Reconnect this disk or verify another copy.",
            );
        } else if v.matched {
            ui.strong("All recorded files matched on this disk.");
            if let Some(size) = v.verified_payload_bytes {
                row(ui, "Verified files", &bytes(size));
            }
        } else {
            warning(
                ui,
                "Verification failed. Check a backup before replacing any files.",
            );
            if let Some(file) = v.files.iter().find(|f| f.status != "match") {
                row(ui, file.status, &file.path);
            }
        }
        if v.readiness_profile == "unsupported_gguf" {
            note(ui, "The readiness checker does not support GGUF yet.");
        }
        note(
            ui,
            "Verification does not run the model or test offline use.",
        );
    });
    if !v.files.is_empty() {
        ui.push_id((&v.plan_id, &v.volume_label), |ui| {
            card(ui, |ui| {
                pages(ui, "File results", &v.files, |ui, file| {
                    row(ui, file.status, &file.path);
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_marker_does_not_present_a_policy_block() {
        assert!(guidance(Blocker::TransferBackendUnqualified).is_none());
        assert!(guidance(Blocker::LicenseNotAllowed).is_some());
    }

    #[test]
    fn long_lists_render_one_page_and_clamp_stale_positions() {
        let ctx = eframe::egui::Context::default();
        let files: Vec<_> = (0..=PAGE_SIZE).collect();
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            let mut visible = Vec::new();
            pages(ui, "Selected", &files, |_, file| visible.push(*file));
            assert_eq!(visible, files[..PAGE_SIZE]);

            let id = ui.make_persistent_id("Excluded");
            ctx.data_mut(|d| d.insert_temp(id, usize::MAX));
            visible.clear();
            pages(ui, "Excluded", &files, |_, file| visible.push(*file));
            assert_eq!(visible, [PAGE_SIZE]);
        });
        frame.textures_delta.clear();
    }
}
