//! Saved decisions and fresh disk checks are separate observations.
use crate::{
    engine::{Job, Operation, Reviewed},
    style::{Pick, action, bytes, card, colors, note, path_input, row, section, title, warning},
};
use eframe::egui::{
    Button, CollapsingHeader, Color32, ComboBox, Id, Label, RichText, Role, ScrollArea, Stroke,
    StrokeKind, TextEdit, TextWrapMode, Ui, WidgetInfo,
};
use modelprepper::{
    inventory::EvidenceStatus,
    plan::Blocker,
    vault::{Decision, Proposal, SealedVerification, SignaturePolicy},
};

const PAGE_SIZE: usize = 12;

pub(super) fn pages<T>(ui: &mut Ui, name: &str, items: &[T], mut render: impl FnMut(&mut Ui, &T)) {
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
            let prev = ui.add_enabled(page > 0, Button::new("Previous"));
            prev.widget_info(|| {
                WidgetInfo::labeled(Role::Button, page > 0, format!("Previous: {name}"))
            });
            if prev.clicked() {
                page -= 1;
            }
            ui.label(format!("Page {} of {}", page + 1, last + 1));
            let next = ui.add_enabled(page < last, Button::new("Next"));
            next.widget_info(|| {
                WidgetInfo::labeled(Role::Button, page < last, format!("Next: {name}"))
            });
            if next.clicked() {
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

fn files_label(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
}

fn fact(ui: &mut Ui, label: &str, value: &str) {
    note(ui, label);
    ui.add(
        Label::new(
            RichText::new(value)
                .size(18.)
                .strong()
                .color(colors(ui).ink),
        )
        .wrap(),
    );
}

fn overview(ui: &mut Ui, p: &Proposal) {
    let r = &p.review;
    let count = files_label(r.selected_files.len());
    let amount = bytes(r.payload_bytes);
    if ui.available_width() >= 540. {
        ui.columns(3, |columns| {
            fact(&mut columns[0], "Selection", &count);
            fact(&mut columns[1], "Total size", &amount);
            fact(&mut columns[2], "Destination", &r.volume_label);
        });
    } else {
        row(ui, "Selection", &format!("{count}, {amount}"));
        row(ui, "Destination", &r.volume_label);
    }
    for file in &r.selection {
        row(ui, "Selected GGUF", file);
    }
}

fn ids(ui: &mut Ui, p: &Proposal) {
    row(ui, "Commit", &p.review.inventory.source.resolved_revision);
    row(ui, "Plan", &p.plan_id);
    row(ui, "Vault ID", &p.review.vault_id);
    row(ui, "Disk ID", &p.review.volume_id);
}

fn evidence(ui: &mut Ui, p: &Proposal) {
    let r = &p.review;
    let license = &r.inventory.license;
    let status = match license.status {
        EvidenceStatus::Matched => "License text matched",
        EvidenceStatus::Unreviewed => "Unreviewed",
        EvidenceStatus::Conflicting => "Conflicting evidence",
        EvidenceStatus::NoticePresent => "Notice requires review",
    };
    section(ui, "LICENSE AND TERMS");
    row(ui, "License", &license.license_id);
    row(ui, "Evidence", status);
    for item in &r.evidence {
        CollapsingHeader::new(format!("Read saved text from {}", item.path))
            .id_salt(("evidence", &item.path))
            .wrap_mode(TextWrapMode::Wrap)
            .show(ui, |ui| {
                row(ui, "SHA-256", &item.sha256);
                note(
                    ui,
                    "Publisher text follows. Check separate terms and local rules before use.",
                );
                ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                    ui.add(Label::new(&item.text).wrap().selectable(true));
                });
            });
    }
    if !r.terms_not_captured.is_empty() {
        warning(
            ui,
            "Some publisher terms are missing from this review. Check them before approving.",
        );
        pages(
            ui,
            "Terms without saved text",
            &r.terms_not_captured,
            |ui, term| {
                row(ui, &term.reason, &term.path);
            },
        );
    }
}

pub(super) fn decision_label(decision: Decision) -> &'static str {
    match decision {
        Decision::Pending => "Awaiting your decision",
        Decision::Approved => "Approval recorded",
        Decision::Rejected => "Rejected",
    }
}

pub fn review(ui: &mut Ui, p: &Proposal) {
    let r = &p.review;
    let source = &r.inventory.source;
    section(ui, "SOURCE REVIEW");
    title(ui, &source.repo_id);
    ui.push_id(("review", &p.plan_id), |ui| {
        card(ui, |ui| {
            ui.strong(decision_label(p.decision));
            if !p.policy_current {
                warning(ui, "Vault policy has changed. Request a new review.");
            }
            for reason in r.blockers.iter().copied().filter_map(guidance) {
                warning(ui, reason);
            }
            overview(ui, p);
            row(ui, "Requested version", &source.requested_revision);
            row(ui, "Pinned commit", &source.resolved_revision);
            ui.collapsing("Plan and disk identifiers", |ui| {
                row(ui, "Plan", &p.plan_id);
                if ui.button("Copy plan ID").clicked() {
                    ui.ctx().copy_text(p.plan_id.clone());
                }
                row(ui, "Vault ID", &r.vault_id);
                row(ui, "Disk ID", &r.volume_id);
            });
            if r.selected_files.is_empty() {
                warning(ui, "No files selected.");
            } else {
                ui.collapsing(
                    format!("Inspect {}", files_label(r.selected_files.len())),
                    |ui| {
                        pages(ui, "Files to keep", &r.selected_files, |ui, file| {
                            row(ui, &bytes(file.size_bytes), &file.path);
                        });
                    },
                );
            }
            if !r.excluded_files.is_empty() {
                ui.collapsing(
                    format!("Excluded files ({})", r.excluded_files.len()),
                    |ui| {
                        pages(ui, "Excluded files", &r.excluded_files, |ui, path| {
                            ui.add(Label::new(path).wrap());
                        });
                    },
                );
            }
            note(ui, "A saved review does not verify a local copy.");
        });
        card(ui, |ui| evidence(ui, p));
    });
}

// These gates only choose which confirmations to offer. The engine rechecks
// the actual review, grant and destination when the user confirms.
fn policy_clear(current: bool, blockers: &[Blocker]) -> bool {
    current
        && blockers
            .iter()
            .all(|b| *b == Blocker::TransferBackendUnqualified)
}

fn transfer_hold(p: &Reviewed) -> Option<&'static str> {
    if !policy_clear(p.policy_current, &p.review.blockers) {
        Some("Resolve the issues above and request a new review before downloading.")
    } else if p.review.selected_files.is_empty() {
        Some("Choose files to keep and request a new review.")
    } else if p.destination_state != "mounted" || p.read_only {
        Some("Reconnect the original disk with write access and reopen this review.")
    } else if !matches!(p.route, "direct" | "proxy" | "socks5h") {
        Some("Check your proxy settings and reopen this review.")
    } else {
        None
    }
}

fn offered(decision: Decision, held: bool, op: Operation) -> bool {
    match op {
        Operation::Reject => decision != Decision::Rejected,
        Operation::Approve => decision != Decision::Rejected && !held,
        Operation::Fetch => decision == Decision::Approved && !held,
    }
}

fn folders(ui: &mut Ui, p: &Reviewed) {
    row(ui, "Models", &p.destination.display().to_string());
    row(ui, "Temporary files", &p.staging.display().to_string());
    row(ui, "Network route", p.route);
}

fn limits(ui: &mut Ui, p: &Reviewed) {
    row(ui, "Storage limit", &bytes(p.storage_limit));
    row(ui, "Keep free", &bytes(p.review.min_free_bytes));
    row(
        ui,
        "Weekly limit",
        &modelprepper::settings::format_size(p.weekly_limit),
    );
}

pub fn controls(ui: &mut Ui, p: &Reviewed) -> Option<Operation> {
    if p.decision == Decision::Rejected {
        note(ui, "Rejection is final for this exact review.");
        return None;
    }
    let hold = transfer_hold(p);
    let mut next = None;
    card(ui, |ui| {
        section(ui, "TRANSFER SETTINGS");
        folders(ui, p);
        ui.collapsing("Storage and weekly limits", |ui| limits(ui, p));
        note(ui, "Allow extra disk space for temporary files.");
        ui.separator();
        if let Some(reason) = hold {
            warning(ui, reason);
        } else if p.decision == Decision::Approved {
            ui.strong("Download approved files");
            note(
                ui,
                "The vault checks your permission again before downloading. Refresh approval if connection limits changed.",
            );
        } else {
            ui.strong("Allow future downloads?");
            note(
                ui,
                "Approval lets the desktop, command line and matching watches download these files. You will confirm your choice next.",
            );
        }
        ui.horizontal_wrapped(|ui| {
            for (op, label) in [
                (Operation::Fetch, "Download..."),
                (
                    Operation::Approve,
                    if p.decision == Decision::Approved {
                        "Refresh approval..."
                    } else {
                        "Approve..."
                    },
                ),
                (Operation::Reject, "Reject..."),
            ] {
                if !offered(p.decision, hold.is_some(), op) {
                    continue;
                }
                let primary = op == Operation::Fetch
                    || (op == Operation::Approve && p.decision == Decision::Pending);
                let clicked = if primary {
                    action(ui, label)
                } else {
                    ui.button(label).clicked()
                };
                if clicked {
                    next = Some(op);
                }
            }
        });
    });
    next
}

pub fn confirm(ui: &mut Ui, p: &Reviewed, op: Operation) -> bool {
    if !offered(p.decision, transfer_hold(p).is_some(), op) {
        warning(ui, "This action is unavailable. Reopen the saved review.");
        return false;
    }
    let (heading, button) = match op {
        Operation::Approve if p.decision == Decision::Approved => {
            ("Refresh approval?", "Refresh approval")
        }
        Operation::Approve => ("Allow transfers for this review?", "Approve transfers"),
        Operation::Reject => ("Reject this review permanently?", "Reject permanently"),
        Operation::Fetch => ("Download the approved files?", "Start download"),
    };
    let r = &p.review;
    section(ui, "CONFIRM YOUR DECISION");
    title(ui, heading);
    match op {
        Operation::Approve => {
            warning(
                ui,
                "Approval lets the desktop, command line and matching watches download this exact selection. A watch can run while this window is closed.",
            );
            note(
                ui,
                "Approval alone starts no download and creates no schedule. Check the license, notices and publisher terms before approving.",
            );
        }
        Operation::Reject => warning(
            ui,
            "Rejection is final for this plan. It removes any saved permission for future downloads. Existing preserved copies stay on disk.",
        ),
        Operation::Fetch => warning(
            ui,
            "This may contact Hugging Face and its download hosts using the route below. The app rechecks your permission and verifies the selected files before saving the copy.",
        ),
    }
    card(ui, |ui| {
        ui.heading(&r.inventory.source.repo_id);
        overview(ui, p);
        row(ui, "License", &r.inventory.license.license_id);
        row(
            ui,
            "File profile",
            p.profile
                .as_deref()
                .unwrap_or("Unknown under the current policy"),
        );
        row(ui, "Exact size", &format!("{} bytes", r.payload_bytes));
        if !r.terms_not_captured.is_empty() && op != Operation::Reject {
            warning(
                ui,
                "This review is missing some publisher terms. Check them before continuing.",
            );
        }
        ui.separator();
        ids(ui, p);
    });
    if op != Operation::Reject {
        card(ui, |ui| {
            section(ui, "DESTINATION AND LIMITS");
            folders(ui, p);
            limits(ui, p);
            note(
                ui,
                "Downloads require extra temporary space. Disk and network usage can exceed the selected file size.",
            );
        });
    }
    ui.push_id(("confirm", &p.plan_id, button), |ui| {
        if op == Operation::Reject {
            let response = ui.add(
                Button::new(RichText::new(button).strong().color(Color32::WHITE))
                    .wrap()
                    .fill(Color32::from_rgb(151, 44, 44))
                    .corner_radius(7),
            );
            if response.gained_focus() {
                response.scroll_to_me(Some(eframe::egui::Align::Center));
            }
            if response.has_focus() || response.hovered() {
                ui.painter().rect_stroke(
                    response.rect.expand(2.),
                    8,
                    Stroke::new(2., colors(ui).focus),
                    StrokeKind::Outside,
                );
            }
            response.clicked()
        } else {
            action(ui, button)
        }
    })
    .inner
}

pub(super) fn verified(
    ui: &mut Ui,
    v: &SealedVerification,
    submit: &mut Option<Job>,
    go: &mut Option<crate::Proceed>,
) {
    let tools = crate::restore::is_tool(&v.repo_id, &v.provenance);
    section(ui, "FILE VERIFICATION");
    title(ui, &v.repo_id);
    card(ui, |ui| {
        if v.action == "offline" {
            warning(
                ui,
                "No files checked. Reconnect this disk or verify another copy.",
            );
        } else if v.matched {
            ui.label(
                RichText::new("All recorded files matched on this disk.")
                    .strong()
                    .color(colors(ui).good),
            );
            if let Some(size) = v.verified_payload_bytes {
                row(ui, "Verified size", &bytes(size));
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
        row(ui, "Disk", &v.volume_label);
        row(ui, "Disk state", v.volume_state);
        row(ui, "Source", &v.provenance);
        row(
            ui,
            if tools { "Local revision" } else { "Commit" },
            &v.resolved_revision,
        );
        row(ui, "Plan", &v.plan_id);
        if v.readiness_profile == "unsupported_gguf" {
            note(ui, "The readiness checker does not support GGUF yet.");
        }
        if tools {
            note(
                ui,
                "This check compares local files. It does not verify the publisher or run the tools.",
            );
            if v.copy_kind == "custody" && v.matched && v.action == "verified" {
                crate::restore::offer(ui, &v.repo_id, &v.plan_id, go);
            }
        } else {
            note(
                ui,
                "Verification does not run the model or test offline use.",
            );
        }
    });
    crate::inspection::offer(ui, v, submit);
    if v.matched
        && v.action == "verified"
        && let Some(bundle) = &v.bundle_path
    {
        offer_signature_check(ui, &v.plan_id, &v.volume_label, bundle, submit);
    }
    if !v.files.is_empty() {
        ui.push_id((&v.plan_id, &v.volume_label), |ui| {
            card(ui, |ui| {
                pages(ui, "File results", &v.files, |ui, file| {
                    row(ui, file.status, &file.path);
                });
            });
        });
    }
    if ui.button("Back to library").clicked() {
        *submit = Some(Job::Open);
    }
}

fn offer_signature_check(
    ui: &mut Ui,
    plan_id: &str,
    volume_label: &str,
    bundle: &std::path::Path,
    submit: &mut Option<Job>,
) {
    let base_id = Id::unique(("sig_verify", plan_id, volume_label, bundle));
    let policy_id = base_id.with("policy");
    let key_id = base_id.with("expected_key");
    let anchor_id = base_id.with("trust_anchor");

    let mut policy_idx = ui.ctx().data(|d| d.get_temp::<u8>(policy_id)).unwrap_or(0);
    let mut expected_key = ui
        .ctx()
        .data(|d| d.get_temp::<String>(key_id))
        .unwrap_or_default();
    let mut anchor_path = ui
        .ctx()
        .data(|d| d.get_temp::<String>(anchor_id))
        .unwrap_or_default();

    let (policy, policy_label) = match policy_idx {
        1 => (SignaturePolicy::PqRequired, "PQ required"),
        2 => (SignaturePolicy::HybridRequired, "Hybrid required"),
        _ => (SignaturePolicy::AllowLegacy, "Allow legacy"),
    };

    card(ui, |ui| {
        section(ui, "OPTIONAL OWNER SIGNATURE CHECK");
        note(
            ui,
            "Verify an offline owner signature (.modelprepper-bundle.sig.json) using Ed25519, FIPS 204 ML-DSA-65, or hybrid mode. Owner signatures do not verify licenses or authorize transfers.",
        );
        let p_label = ui.label("Verification policy").id;
        ComboBox::from_id_salt(base_id.with("policy_combo"))
            .width(ui.available_width().min(220.))
            .selected_text(policy_label)
            .show_ui(ui, |ui| {
                for (idx, text) in [
                    (0u8, "Allow legacy"),
                    (1u8, "PQ required"),
                    (2u8, "Hybrid required"),
                ] {
                    if ui.selectable_label(policy_idx == idx, text).clicked() {
                        policy_idx = idx;
                    }
                }
            })
            .response
            .labelled_by(p_label);
        ui.ctx().data_mut(|d| d.insert_temp(policy_id, policy_idx));

        let k_label = ui.label("Expected key ID or public key (optional)").id;
        if ui
            .add(
                TextEdit::singleline(&mut expected_key)
                    .id(base_id.with("key_field"))
                    .char_limit(3905)
                    .desired_width(f32::INFINITY)
                    .hint_text("64-hex key_id/Ed25519 key or 3904-hex ML-DSA-65 key"),
            )
            .labelled_by(k_label)
            .changed()
        {
            ui.ctx()
                .data_mut(|d| d.insert_temp(key_id, expected_key.clone()));
        }

        let before_anchor = anchor_path.clone();
        path_input(
            ui,
            "Trust anchor JSON (optional)",
            &mut anchor_path,
            "Full path to trust-anchor.json",
            Pick::LocatorManifest,
        );
        if anchor_path != before_anchor {
            ui.ctx()
                .data_mut(|d| d.insert_temp(anchor_id, anchor_path.clone()));
        }

        let key_trimmed = expected_key.trim();
        let key_valid = key_trimmed.is_empty()
            || modelprepper::vault::validate_expected_key_or_id_hex(key_trimmed).is_ok();
        if !key_valid {
            warning(
                ui,
                "Enter a 64-hex key_id/Ed25519 public key or a 3904-hex ML-DSA-65 public key, or clear the field.",
            );
        }
        let anchor_trimmed = anchor_path.trim();
        let anchor_valid =
            anchor_trimmed.is_empty() || std::path::Path::new(anchor_trimmed).is_absolute();
        if !anchor_valid {
            warning(
                ui,
                "Enter a full path to the trust anchor JSON file or clear the field.",
            );
        }
        if ui
            .add_enabled_ui(key_valid && anchor_valid, |ui| {
                action(ui, "Verify owner signature")
            })
            .inner
        {
            *submit = Some(Job::VerifySignature {
                bundle: bundle.to_owned(),
                expected_public_key: (!key_trimmed.is_empty()).then(|| key_trimmed.to_owned()),
                policy,
                trust_anchor: (!anchor_trimmed.is_empty())
                    .then(|| std::path::PathBuf::from(anchor_trimmed)),
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_marker_does_not_present_a_policy_block() {
        let marker = Blocker::TransferBackendUnqualified;
        assert!(guidance(marker).is_none());
        assert!(guidance(Blocker::LicenseNotAllowed).is_some());
        assert!(policy_clear(true, &[marker]));
        assert!(!policy_clear(false, &[marker]));
        assert!(!policy_clear(true, &[marker, Blocker::LicenseNotAllowed]));
    }

    #[test]
    fn only_approved_reviews_can_offer_downloads_and_rejection_is_final() {
        use Decision::*;
        use Operation::*;
        assert!(offered(Pending, false, Approve));
        assert!(!offered(Pending, false, Fetch));
        assert!(offered(Approved, false, Fetch));
        assert!(offered(Approved, false, Approve));
        for decision in [Pending, Approved] {
            assert!(!offered(decision, true, Approve));
            assert!(!offered(decision, true, Fetch));
            assert!(offered(decision, true, Reject));
        }
        for op in [Approve, Fetch, Reject] {
            assert!(!offered(Rejected, false, op));
        }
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
