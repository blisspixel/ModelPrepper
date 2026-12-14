use super::*;
use crate::vault::{setup, status};

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("config.toml");
    setup(
        &path,
        Some(&root.join("vault")),
        Some("10MB"),
        Some("1MB"),
        true,
    )
    .unwrap();
    let backup = root.join("second disk");
    fs::create_dir(&backup).unwrap();
    (dir, path, backup)
}
fn load(path: &Path) -> Config {
    locate(&Config::parse(&read_text(path).unwrap()).unwrap(), path).unwrap()
}

#[test]
fn retry_across_each_write_preserves_config_and_finishes_only_once() {
    for stop in ["intent", "marker", "config"] {
        let (_dir, path, backup) = fixture();
        let before = format!("{}\n# preserve this note", read_text(&path).unwrap());
        fs::write(&path, &before).unwrap();
        let preview = register_volume(&path, "offsite", &backup, None).unwrap();
        assert_eq!(preview.shared_with, ["primary"]);
        assert!(!preview.transfer_authorized && preview.workspace_bytes.is_none());
        assert_eq!(preview.confirmation.len(), 64);
        let output = crate::present::render_registration(&preview, false, 40);
        assert!(output.contains(&format!("--confirm {}", preview.confirmation)));
        assert!(output.contains("Shared filesystem with primary"));
        assert_eq!(read_text(&path).unwrap(), before);
        assert!(fs::read_dir(&backup).unwrap().next().is_none());
        let err = register(
            &path,
            "offsite",
            &backup,
            Some(&preview.confirmation),
            |phase| {
                if phase == stop {
                    return Err(Error::new("stop", "interrupted"));
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "stop");
        if stop != "config" {
            assert_eq!(read_text(&path).unwrap(), before);
            assert_eq!(status(&load(&path)).unwrap().volumes.len(), 1);
            let fresh = register_volume(&path, "offsite", &backup, None).unwrap();
            let done =
                register_volume(&path, "offsite", &backup, Some(&fresh.confirmation)).unwrap();
            let output = crate::present::render_registration(&done, false, 40);
            assert!(!output.contains("--confirm"));
            assert!(output.contains("--volume offsite"));
        }
        assert!(read_text(&path).unwrap().starts_with(&before));
        let config = load(&path);
        let first = status(&config).unwrap();
        assert_eq!(first.volumes.len(), 2);
        assert!(first.volumes.iter().all(|v| v.state == "mounted"));
        assert_eq!(first.vault_id, preview.vault_id);
        assert!(first.replicas.is_empty());
        assert_eq!(status(&config).unwrap().volumes.len(), 2);
        assert!(register_volume(&path, "offsite", &backup, Some(&preview.confirmation)).is_err());
        assert_eq!(fs::read_dir(&backup).unwrap().count(), 1);
    }
}

#[test]
fn confirmation_binds_configuration_target_and_disk_name() {
    let (_dir, path, backup) = fixture();
    let preview = register_volume(&path, "offsite", &backup, None).unwrap();
    let attempt = |label: &str, folder: &Path| {
        register_volume(&path, label, folder, Some(&preview.confirmation))
    };
    let other = backup.with_file_name("other");
    fs::create_dir(&other).unwrap();
    assert_eq!(
        attempt("different", &backup).unwrap_err().code,
        "registration_changed"
    );
    assert_eq!(
        attempt("offsite", &other).unwrap_err().code,
        "registration_changed"
    );
    assert!(attempt("PRIMARY", &other).is_err());
    assert!(attempt("invalid label", &other).is_err());
    let config = load(&path);
    let staging = config.stage_dir();
    fs::create_dir_all(&staging).unwrap();
    assert_eq!(
        attempt("backup", &staging).unwrap_err().code,
        "overlapping_vault_paths"
    );
    assert!(attempt("backup", &config.catalog_path).is_err());
    assert!(attempt("backup", &config.volumes[0].path).is_err());
    assert!(attempt("backup", Path::new("relative")).is_err());
    let keep = backup.join("private");
    fs::write(&keep, b"mine").unwrap();
    assert_eq!(
        attempt("offsite", &backup).unwrap_err().code,
        "directory_not_empty"
    );
    assert_eq!(fs::read(&keep).unwrap(), b"mine");
    fs::remove_file(keep).unwrap();
    #[cfg(unix)]
    {
        fs::rename(&backup, backup.with_file_name("detached")).unwrap();
        fs::create_dir(&backup).unwrap();
        assert_eq!(
            attempt("offsite", &backup).unwrap_err().code,
            "registration_changed"
        );
        let link = backup.with_file_name("link");
        std::os::unix::fs::symlink(&backup, &link).unwrap();
        assert!(register_volume(&path, "link", &link, None).is_err());
    }
    let plan = register_volume(&path, "offsite", &backup, None).unwrap();
    crate::settings::set(&path, "quota", "11MB").unwrap();
    assert_eq!(
        register_volume(&path, "offsite", &backup, Some(&plan.confirmation))
            .unwrap_err()
            .code,
        "registration_changed"
    );
    assert!(!backup.join(MARKER).exists());
    assert_eq!(load(&path).storage.max_stored_bytes, 11_000_000);
    let _writer = open_catalog(&config, false).unwrap();
    assert_eq!(
        crate::settings::set(&path, "quota", "12MB")
            .unwrap_err()
            .code,
        "writer_busy"
    );
    assert_eq!(attempt("offsite", &backup).unwrap_err().code, "writer_busy");
}

#[test]
fn altered_marker_and_settings_are_refused_and_a_later_disconnect_is_reported() {
    let (_dir, path, backup) = fixture();
    let original = read_text(&path).unwrap();
    let token = register_volume(&path, "backup", &backup, None)
        .unwrap()
        .confirmation;
    let err = register(&path, "backup", &backup, Some(&token), |step| {
        if step == "marker" {
            fs::write(&path, format!("{original}\n# external change")).unwrap();
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(err.code, "registration_changed");
    assert!(read_text(&path).unwrap().ends_with("# external change"));
    let marker = backup.join(MARKER);
    let expected = fs::read(&marker).unwrap();
    fs::copy(load(&path).volumes[0].path.join(MARKER), &marker).unwrap();
    assert!(register_volume(&path, "backup", &backup, None).is_err());
    fs::write(&marker, &expected).unwrap();
    let token = register_volume(&path, "backup", &backup, None)
        .unwrap()
        .confirmation;
    register(&path, "backup", &backup, Some(&token), |step| {
        if step == "config" {
            fs::remove_file(&marker).unwrap();
            return Err(Error::new("stop", "interrupted"));
        }
        Ok(())
    })
    .unwrap_err();
    let report = status(&load(&path)).unwrap();
    assert!(
        report
            .volumes
            .iter()
            .any(|v| v.label == "backup" && v.state == "identity_missing")
    );
    assert!(
        report
            .volumes
            .iter()
            .any(|v| v.label == "primary" && v.state == "mounted")
    );
    fs::write(&marker, &expected).unwrap();
    assert_eq!(status(&load(&path)).unwrap().volumes.len(), 2);
}

#[test]
fn replacement_after_interruption_cannot_inherit_the_old_disk_identity() {
    let (_dir, path, backup) = fixture();
    let preview = || {
        register_volume(&path, "other", &backup, None)
            .unwrap()
            .confirmation
    };
    register(&path, "other", &backup, Some(&preview()), |step| {
        if step == "marker" {
            return Err(Error::new("stop", "interrupted"));
        }
        Ok(())
    })
    .unwrap_err();
    let old = backup.with_file_name("removed");
    fs::rename(&backup, &old).unwrap();
    fs::create_dir(&backup).unwrap();
    register_volume(&path, "other", &backup, Some(&preview())).unwrap();
    let id = |p: &Path| read_identity(&p.join(MARKER)).unwrap().volume_id;
    assert_ne!(id(&old), id(&backup));
    fs::rename(&backup, backup.with_file_name("new")).unwrap();
    fs::rename(old, &backup).unwrap();
    assert!(
        status(&load(&path))
            .unwrap()
            .volumes
            .iter()
            .any(|v| v.state == "identity_mismatch")
    );
}

#[test]
fn interrupted_temporary_marker_is_retried_without_discarding_unrelated_bytes() {
    let (_dir, path, backup) = fixture();
    let preview = || {
        register_volume(&path, "other", &backup, None)
            .unwrap()
            .confirmation
    };
    register(&path, "other", &backup, Some(&preview()), |step| {
        if step == "intent" {
            return Err(Error::new("stop", "interrupted"));
        }
        Ok(())
    })
    .unwrap_err();
    let catalog = open_catalog(&load(&path), false).unwrap();
    let id = pending_id(&catalog, "other", backup.to_str().unwrap())
        .unwrap()
        .unwrap();
    drop(catalog);
    let pending = backup.join(scratch(&id).unwrap());
    fs::write(&pending, b"unrelated").unwrap();
    assert!(register_volume(&path, "other", &backup, Some(&preview())).is_err());
    assert_eq!(fs::read(&pending).unwrap(), b"unrelated");
    fs::write(&pending, b"{\"schema").unwrap();
    register_volume(&path, "other", &backup, Some(&preview())).unwrap();
    assert!(!pending.exists());
    assert_eq!(status(&load(&path)).unwrap().volumes.len(), 2);
}

#[test]
fn a_folder_swapped_after_intent_does_not_receive_a_marker() {
    let (dir, path, backup) = fixture();
    let preview = register_volume(&path, "offsite", &backup, None).unwrap();
    let err = register(
        &path,
        "offsite",
        &backup,
        Some(&preview.confirmation),
        |phase| {
            if phase == "intent" {
                fs::rename(&backup, dir.path().join("original")).unwrap();
                fs::create_dir(&backup).unwrap();
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "registration_changed");
    assert!(fs::read_dir(&backup).unwrap().next().is_none());
    assert_eq!(status(&load(&path)).unwrap().volumes.len(), 1);
}

#[test]
fn reviewed_settings_recheck_bytes_and_vault_under_the_writer_lock() {
    let (_dir, path, _backup) = fixture();
    let original = read_text(&path).unwrap();
    let config = load(&path);
    let id = status(&config).unwrap().vault_id;
    let hash = digest(original.as_bytes());
    let save =
        |hash: &str, id: &str| crate::settings::set_if_unchanged(&path, "quota", "11MB", hash, id);
    assert_eq!(
        save(&hash, "different").unwrap_err().code,
        "settings_changed"
    );
    assert_eq!(save("different", &id).unwrap_err().code, "settings_changed");
    let lock = open_catalog(&config, false).unwrap();
    assert!(save(&hash, &id).is_err());
    assert_eq!(read_text(&path).unwrap(), original);
    drop(lock);
    assert!(save(&hash, &id).unwrap().policy_changed);
    assert!(save(&hash, &id).is_err());
    let mut overview = crate::vault::overview(&load(&path)).unwrap();
    assert_eq!(overview.summary.storage_limit_bytes, 11_000_000);
    assert_eq!(overview.summary.recorded_bytes, Some(0));
    assert!(overview.summary.timer_installed.is_none());
    assert!(overview.summary.next_run.is_none());
    assert!(!overview.summary.automatic_expiration);
    let text = crate::present::render_overview(&overview, false, 100);
    assert!(text.contains("timer not checked"));
    assert!(text.contains("0 without a backup"));
    overview.summary.storage_limit_bytes = crate::settings::UNLIMITED;
    overview.summary.recorded_bytes = Some(crate::settings::UNLIMITED);
    assert!(!crate::present::render_overview(&overview, false, 100).contains("unlimited"));
}
