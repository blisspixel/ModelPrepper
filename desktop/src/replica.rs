//! Explicit, offline replication of an existing custody record.
use super::*;
use modelprepper::{Config, Error};
use std::path::PathBuf;

pub struct Options {
    status: vault::Status,
    checked: vault::SealedVerification,
    reserve: u64,
    limit: u64,
}

pub struct Request {
    retry: bool,
    vault: String,
    plan: String,
    source_id: String,
    destination_id: String,
    destination: String,
    source_path: PathBuf,
    destination_path: PathBuf,
    reserve: u64,
    limit: u64,
}

fn changed() -> Error {
    Error::new(
        "replica_changed",
        "The model, disks or limits changed. Refresh the library and check the original again.",
    )
}

fn recorded(status: &vault::Status, plan: &str, label: &str) -> bool {
    status
        .replicas
        .iter()
        .any(|r| r.plan_id == plan && r.volume_label == label)
}

pub fn offer(
    ui: &mut Ui,
    status: &vault::Status,
    copy: &vault::PreservedCopy,
    submit: &mut Option<Job>,
) {
    if status.volumes.len() < 2 {
        note(
            ui,
            "Choose Add backup disk in Library to register a second disk.",
        );
    } else if status
        .volumes
        .iter()
        .any(|v| v.label != copy.volume_label && !recorded(status, &copy.plan_id, &v.label))
    {
        if ui.button("Check original for a second copy").clicked() {
            *submit = Some(Job::ReplicaOptions(copy.plan_id.clone()));
        }
    } else {
        note(ui, "Backup recorded. Verify its files on the backup disk.");
        if ui.button("Check original to retry a backup").clicked() {
            *submit = Some(Job::ReplicaOptions(copy.plan_id.clone()));
        }
    }
}

pub fn options(
    config: &Config,
    plan: &str,
    progress: impl FnMut(u64, u64) -> bool,
) -> modelprepper::Result<Box<Options>> {
    let checked = vault::verify_sealed_with_progress(config, plan, None, progress)?;
    if !checked.matched {
        return Err(Error::new(
            "source_unverified",
            "Connect the original disk and use Verify files on this disk to inspect the original before copying.",
        ));
    }
    let status = vault::status(config)?;
    if !status.preserved.iter().any(|copy| {
        copy.plan_id == plan
            && copy.volume_label == checked.volume_label
            && copy.provenance == checked.provenance
            && copy.repo_id == checked.repo_id
            && copy.resolved_revision == checked.resolved_revision
    }) {
        return Err(changed());
    }
    Ok(Box::new(Options {
        status,
        checked,
        reserve: config.storage.min_free_bytes,
        limit: config.storage.max_stored_bytes,
    }))
}

fn writable(volume: &vault::VolumeStatus) -> bool {
    volume.state == "mounted"
        && !volume.read_only
        && !matches!(
            volume.filesystem_role,
            vault::FilesystemRole::Refused | vault::FilesystemRole::Unmeasured
        )
}

impl Options {
    fn request(&self, volume: &vault::VolumeStatus) -> Option<Box<Request>> {
        let source = self
            .status
            .volumes
            .iter()
            .find(|v| v.label == self.checked.volume_label && v.state == "mounted")?;
        if source.volume_id == volume.volume_id || !writable(volume) {
            return None;
        }
        Some(Box::new(Request {
            retry: recorded(&self.status, &self.checked.plan_id, &volume.label),
            vault: self.status.vault_id.clone(),
            plan: self.checked.plan_id.clone(),
            source_id: source.volume_id.clone(),
            source_path: source.path.clone(),
            destination_id: volume.volume_id.clone(),
            destination: volume.label.clone(),
            destination_path: volume.path.clone(),
            reserve: self.reserve,
            limit: self.limit,
        }))
    }
}

pub fn execute(
    config: &Config,
    request: Request,
    progress: impl FnMut(u64, u64) -> bool,
) -> modelprepper::Result<vault::Replica> {
    let status = vault::status(config)?;
    if request.reserve != config.storage.min_free_bytes
        || request.limit != config.storage.max_stored_bytes
        || !status.volumes.iter().any(|v| {
            v.volume_id == request.source_id
                && v.path == request.source_path
                && v.state == "mounted"
        })
        || !status.volumes.iter().any(|v| {
            v.volume_id == request.destination_id
                && v.path == request.destination_path
                && v.label == request.destination
                && writable(v)
        })
        || recorded(&status, &request.plan, &request.destination) != request.retry
    {
        return Err(changed());
    }
    vault::replica_for_with_progress(
        config,
        &request.plan,
        &request.destination,
        vault::ReplicaExpectation {
            vault_id: &request.vault,
            source_volume_id: &request.source_id,
            destination_volume_id: &request.destination_id,
        },
        progress,
    )
}

pub fn choose(ui: &mut Ui, options: &Options, submit: &mut Option<Job>) {
    title(ui, "Choose a backup disk");
    let c = &options.checked;
    card(ui, |ui| {
        ui.heading(&c.repo_id);
        row(ui, "Revision", &c.resolved_revision);
        row(ui, "Plan", &c.plan_id);
        row(ui, "Origin", &c.provenance);
        row(ui, "Original", &c.volume_label);
        if let Some(volume) = options
            .status
            .volumes
            .iter()
            .find(|v| v.label == c.volume_label)
        {
            row(ui, "From", &volume.path.display().to_string());
        }
        if let Some(size) = c.verified_payload_bytes {
            row(ui, "Verified payload", &bytes(size));
        }
        row(ui, "Per volume limit", &bytes(options.limit));
        row(ui, "Space to keep free", &bytes(options.reserve));
    });
    note(
        ui,
        "Choose a separate physical disk. Folder names alone cannot tell whether two copies share a disk. Copying leaves the original in place and checks the files again.",
    );
    for volume in &options.status.volumes {
        if volume.label == c.volume_label {
            continue;
        }
        ui.push_id(&volume.volume_id, |ui| {
            card(ui, |ui| {
                ui.heading(&volume.label);
                row(ui, "To", &volume.path.display().to_string());
                row(ui, "Disk status", volume.state);
                if let Some(n) = volume.available_bytes {
                    row(ui, "Free space", &bytes(n));
                }
                let retry = recorded(&options.status,&c.plan_id,&volume.label);
                if retry {
                    note(ui,"Already recorded. Retry checks the existing copy or recreates a missing folder. It will not replace damaged files.");
                }
                if !writable(volume) {
                    warning(
                        ui,
                        "Connect the configured backup disk and make sure it is writable.",
                    );
                } else if let Some(request)=options.request(volume) {
                    let verb=if retry {"Retry backup on"} else {"Copy and verify on"};
                    if action(ui,&format!("{verb} {}",volume.label)) {
                        *submit=Some(Job::Replica(request));
                    }
                } else {
                    warning(ui,"Reconnect the original disk and refresh the library.");
                }
            })
        });
    }
    if ui.button("Return to library").clicked() {
        *submit = Some(Job::Open);
    }
}

pub fn receipt(ui: &mut Ui, copy: &vault::Replica, submit: &mut Option<Job>) {
    title(ui, "Second copy verified");
    card(ui, |ui| {
        ui.heading(&copy.repo_id);
        row(ui, "Revision", &copy.resolved_revision);
        row(ui, "Origin", &copy.provenance);
        row(ui, "Backup volume", &copy.volume_label);
        row(ui, "Location", &copy.path.display().to_string());
        row(ui, "Files", &copy.file_count.to_string());
        row(ui, "Payload", &bytes(copy.size_bytes));
    });
    note(
        ui,
        "This checks the recorded file identities. Test your runtime offline separately and keep a private catalog backup.",
    );
    if action(ui, "View library") {
        *submit = Some(Job::Open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn changing_limits_disconnect_and_source_damage_block_confirmed_replication() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let other = root.join("second");
        let source = root.join("existing");
        fs::create_dir(&other).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("model.gguf"), b"tiny").unwrap();
        let path = root.join("config.toml");
        vault::setup_with_backup(
            &path,
            Some(&root.join("vault")),
            Some(&other),
            Some("1MB"),
            Some("1MB"),
            true,
        )
        .unwrap();
        let mut config = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        let imported =
            vault::import_baseline(&config, &source, "example/tiny", &"a".repeat(40), "primary")
                .unwrap();
        let plan = &imported.plan_id;
        let Report::ReplicaOptions(view) =
            engine::run(&path, Job::ReplicaOptions(plan.clone()), |_, _| true).unwrap()
        else {
            panic!()
        };
        let request = || {
            view.status
                .volumes
                .iter()
                .find_map(|v| view.request(v))
                .unwrap()
        };
        assert_eq!(view.checked.verified_payload_bytes, Some(4));
        config.storage.min_free_bytes += 1;
        assert!(execute(&config, *request(), |_, _| true).is_err());
        config.storage.min_free_bytes -= 1;
        let unplugged = root.join("disconnected");
        fs::rename(&other, &unplugged).unwrap();
        assert!(execute(&config, *request(), |_, _| true).is_err());
        assert!(!other.exists());
        fs::rename(unplugged, &other).unwrap();
        let weight = imported.path.join("model.gguf");
        fs::write(&weight, b"oops").unwrap();
        assert!(execute(&config, *request(), |_, _| true).is_err());
        assert!(vault::status(&config).unwrap().replicas.is_empty());
        fs::write(&weight, b"tiny").unwrap();
        let Report::Replica(copy) =
            engine::run(&path, Job::Replica(request()), |_, _| true).unwrap()
        else {
            panic!()
        };
        assert_eq!(copy.provenance, vault::PROVENANCE_LOCAL_BASELINE);
        assert_eq!(fs::read(copy.path.join("model.gguf")).unwrap(), b"tiny");
        assert!(execute(&config, *request(), |_, _| true).is_err());
        let fresh = options(&config, plan, |_, _| true).unwrap();
        let retry = || {
            fresh
                .status
                .volumes
                .iter()
                .find_map(|v| fresh.request(v))
                .unwrap()
        };
        assert!(retry().retry);
        fs::write(copy.path.join("model.gguf"), b"oops").unwrap();
        assert!(execute(&config, *retry(), |_, _| true).is_err());
        assert_eq!(fs::read(copy.path.join("model.gguf")).unwrap(), b"oops");
        fs::rename(&copy.path, root.join("damaged")).unwrap();
        execute(&config, *retry(), |_, _| true).unwrap();
        assert_eq!(fs::read(copy.path.join("model.gguf")).unwrap(), b"tiny");
        fs::rename(root.join("vault/models"), root.join("detached-primary")).unwrap();
        assert!(
            vault::verify_sealed_on_volume(&config, plan, Some("backup"))
                .unwrap()
                .matched
        );
    }
}
