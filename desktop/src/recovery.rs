//! Explicit recovery for a missing catalog. Never rescan or replace an existing one.
use super::*;

pub(super) fn confirm(ui: &mut Ui, preview: &vault::RecoveryPreview, go: &mut Option<Proceed>) {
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
            "Some files or locations need attention. Keep every copy. Check the listed problems before retrying a scan with the CLI.",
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
