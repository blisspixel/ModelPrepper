//! Explicit recovery for a missing catalog. Never rescan or replace an existing one.
use super::*;

pub(super) fn confirm(
    ui: &mut Ui,
    preview: &vault::RecoveryPreview,
    snapshot_path: &mut String,
    snapshot_sha256: &mut String,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    title(ui, "Recover a missing catalog");
    note(
        ui,
        "Only the configuration and disk markers have been checked. No files have been written.",
    );
    card(ui, |ui| {
        row(ui, "Vault", preview.vault_id());
        row(
            ui,
            "New catalog",
            &preview.catalog_path().display().to_string(),
        );
        for (volume, id) in preview.volumes_with_ids() {
            ui.separator();
            ui.strong(&volume.label);
            row(ui, "Location", &volume.path.display().to_string());
            row(ui, "Disk ID", id);
        }
    });
    warning(
        ui,
        "Check that the catalog disk is connected and the original database is really gone. Stop scheduled jobs. Use a private snapshot instead if you need reviews, approvals or publisher history.",
    );
    note(
        ui,
        "Rebuild reads local bundles and checks file hashes. It cannot recover unbundled folders or prove that every model survived. There are no downloads.",
    );
    ui.horizontal_wrapped(|ui| {
        if ui.button("Back").clicked() {
            *go = Some(Proceed::Edit);
        }
        if action(ui, "Rebuild missing catalog") {
            *go = Some(Proceed::Recover);
        }
    });
    ui.collapsing("Restore from a catalog snapshot", |ui| {
        note(
            ui,
            "Restoring a standalone snapshot keeps reviews, approvals and publisher history. Never overwrites an existing catalog.",
        );
        path_input(
            ui,
            "Snapshot file",
            snapshot_path,
            "Full path to catalog-backup file",
            Pick::Binary,
        );
        let sha_label = ui.label("Expected SHA-256 (optional)").id;
        ui.add(
            eframe::egui::TextEdit::singleline(snapshot_sha256)
                .char_limit(65)
                .hint_text("64 lowercase hex characters"),
        )
        .labelled_by(sha_label);
        let sha_trimmed = snapshot_sha256.trim();
        let sha_valid = sha_trimmed.is_empty()
            || modelprepper::validation::validate_hex(&sha_trimmed.to_ascii_lowercase(), 64)
                .is_ok();
        if !sha_valid {
            warning(
                ui,
                "Enter 64 hexadecimal characters for the expected SHA-256, or leave it blank.",
            );
        }
        let trimmed = snapshot_path.trim();
        let snap_path = std::path::Path::new(trimmed);
        if !trimmed.is_empty() && !snap_path.is_absolute() {
            warning(ui, "Choose the snapshot file or enter its full path.");
        }
        let ready = !trimmed.is_empty() && snap_path.is_absolute() && sha_valid;
        ui.add_enabled_ui(ready, |ui| {
            if action(ui, "Restore catalog snapshot") {
                *submit = Some(Job::RestoreSnapshot {
                    snapshot: snap_path.to_path_buf(),
                    sha256: (!sha_trimmed.is_empty()).then(|| sha_trimmed.to_ascii_lowercase()),
                });
            }
        });
    });
}

pub(super) fn result(
    ui: &mut Ui,
    report: &vault::Rebuild,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    title(
        ui,
        if report.status == "rebuilt" {
            "Catalog rebuilt"
        } else {
            "Partial recovery"
        },
    );
    card(ui, |ui| {
        row(ui, "Vault", &report.vault_id);
        row(ui, "Model records", &report.custody_count.to_string());
        row(ui, "Replica records", &report.replica_count.to_string());
        note(
            ui,
            "No download approvals were restored. Compare these records with your own inventory before relying on the vault.",
        );
        if report.custody_count == 0 {
            warning(
                ui,
                "No models recovered. Keep the original folders and check your other disks and catalog backups.",
            );
        }
    });
    if report.status != "rebuilt" {
        warning(
            ui,
            "Some files or locations need attention. Keep every copy. Reconnect any missing disks and check the listed problems before scanning again.",
        );
    }
    for (name, items) in [
        ("Damaged", &report.damaged),
        ("Conflicting plans", &report.conflicts),
        ("Unavailable volumes", &report.offline_volumes),
        ("Folders without bundles", &report.unbundled_directories),
        ("Unconfirmed copies", &report.unconfirmed_copies),
        (
            "Unknown publisher history",
            &report.unknown_upstream_history,
        ),
    ] {
        details::pages(ui, name, items, |ui, item| {
            ui.label(item);
        });
    }
    if action(ui, "Inspect recovered library") {
        *submit = Some(Job::Open);
    }
    if ui.button("Back to setup").clicked() {
        *go = Some(Proceed::Edit);
    }
}

pub(super) fn restored(
    ui: &mut Ui,
    report: &vault::CatalogRestore,
    submit: &mut Option<Job>,
    go: &mut Option<Proceed>,
) {
    title(ui, "Catalog snapshot restored");
    card(ui, |ui| {
        row(ui, "Vault", &report.vault_id);
        row(ui, "Snapshot", &report.snapshot.display().to_string());
        row(ui, "SHA-256", &report.sha256);
        row(ui, "Model records", &report.custody_count.to_string());
        row(ui, "Replica records", &report.replica_count.to_string());
    });
    note(
        ui,
        "The catalog database was restored from your snapshot without contacting a publisher.",
    );
    if action(ui, "Inspect restored library") {
        *submit = Some(Job::Open);
    }
    if ui.button("Back to setup").clicked() {
        *go = Some(Proceed::Edit);
    }
}
