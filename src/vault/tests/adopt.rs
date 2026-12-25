use super::super::review::save_choosing;
use super::{Outcome, PROVENANCE_LOCAL_UPSTREAM, adopt, adopt_stopping, publish_dir};
use crate::{
    Config, Inventory,
    hub::{CapturedEvidence, Resolution},
    integrity::hash_exact,
    inventory::{
        EvidenceStatus, HashAlgorithm, LicenseEvidence, Role, Source, SourceFile, UpstreamHash,
    },
    plan::digest,
    vault::{initialize, preserved_digests, status},
};
use std::fs;
use tempfile::TempDir;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn setup() -> (TempDir, Config) {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let mut config = Config::default_for(root.join("catalog"), root.join("models"));
    config.storage.min_free_bytes = 1024 * 1024;
    initialize(&config).unwrap();
    (dir, config)
}

fn identity(bytes: &[u8], algorithm: HashAlgorithm) -> UpstreamHash {
    let hashed = hash_exact(bytes, bytes.len() as u64, algorithm, |_| {}).unwrap();
    UpstreamHash {
        algorithm,
        value: match algorithm {
            HashAlgorithm::Sha256 => hashed.sha256,
            HashAlgorithm::GitSha1 => hashed.git_sha1.unwrap(),
        },
    }
}

fn source_file(path: &str, bytes: &[u8], role: Role, algorithm: HashAlgorithm) -> SourceFile {
    SourceFile {
        path: path.into(),
        size_bytes: bytes.len() as u64,
        upstream_hash: Some(identity(bytes, algorithm)),
        role,
        required: true,
    }
}

struct Sample {
    _dir: TempDir,
    download: std::path::PathBuf,
    inventory: Inventory,
    evidence: Vec<CapturedEvidence>,
}

fn sample(matched: bool) -> Sample {
    let dir = TempDir::new().unwrap();
    let download = fs::canonicalize(dir.path()).unwrap().join("download");
    fs::create_dir(&download).unwrap();
    let license = b"upstream license text";
    let config = br#"{"model_type":"fixture"}"#;
    let weights = b"weights";
    fs::write(download.join("LICENSE"), license).unwrap();
    fs::write(download.join("config.json"), config).unwrap();
    fs::write(download.join("model.safetensors"), weights).unwrap();
    let inventory = Inventory {
        schema_version: 1,
        source: Source {
            endpoint: "https://huggingface.co".into(),
            repo_type: "model".into(),
            repo_id: "example/model".into(),
            requested_revision: "main".into(),
            resolved_revision: COMMIT.into(),
            gated: false,
            private: false,
        },
        complete: true,
        layout: "transformers-safetensors-v1".into(),
        license: LicenseEvidence {
            license_id: "mit".into(),
            status: if matched {
                EvidenceStatus::Matched
            } else {
                EvidenceStatus::Unreviewed
            },
            paths: vec!["LICENSE".into()],
        },
        files: vec![
            source_file("LICENSE", license, Role::License, HashAlgorithm::GitSha1),
            source_file("config.json", config, Role::Config, HashAlgorithm::GitSha1),
            source_file(
                "model.safetensors",
                weights,
                Role::Weight,
                HashAlgorithm::Sha256,
            ),
        ],
        base: None,
        tokenizer_directory: None,
    };
    let evidence = vec![CapturedEvidence {
        path: "LICENSE".into(),
        sha256: digest(license),
        text: String::from_utf8(license.to_vec()).unwrap(),
    }];
    Sample {
        _dir: dir,
        download,
        inventory,
        evidence,
    }
}

fn stored(config: &Config, sample: &Sample) -> String {
    stored_with(config, sample, &crate::config::FileChoice::default())
}

fn stored_with(config: &Config, sample: &Sample, choice: &crate::config::FileChoice) -> String {
    let catalog = super::super::open_catalog(config, false).unwrap();
    let current = super::super::report(&catalog, config).unwrap();
    let proposal = save_choosing(
        &catalog,
        config,
        Resolution {
            schema_version: 1,
            mode: "resolved_inventory",
            transfer_authorized: false,
            terms_not_captured: Vec::new(),
            hub_repo_id: None,
            hub_created_at: None,
            inventory: sample.inventory.clone(),
            evidence: sample.evidence.clone(),
        },
        (
            current.vault_id,
            current.volumes[0].volume_id.clone(),
            current.volumes[0].available_bytes.unwrap(),
        ),
        choice,
    )
    .unwrap();
    drop(catalog);
    proposal.plan_id
}

#[test]
fn copy_and_move_record_upstream_verified_local_provenance() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let download = sample.download.clone();
    let plan = stored(&config, &sample);
    let mut progress = 0_u32;
    let Outcome::Recorded(adopted) = adopt(&config, &plan, &download, false, &mut |_, _, _, _| {
        progress += 1
    })
    .unwrap() else {
        panic!("expected adoption");
    };
    assert!(progress > 0);
    assert_eq!(adopted.provenance, PROVENANCE_LOCAL_UPSTREAM);
    assert_eq!(adopted.resolved_revision, COMMIT);
    assert!(!adopted.moved);
    assert!(download.join("model.safetensors").exists());
    assert_eq!(
        fs::read(adopted.path.join("model.safetensors")).unwrap(),
        b"weights"
    );
    let reported = status(&config).unwrap();
    assert_eq!(reported.preserved.len(), 1);
    assert_eq!(reported.preserved[0].repo_id, "example/model");
    assert_eq!(reported.preserved[0].resolved_revision, COMMIT);
    assert_eq!(reported.preserved[0].provenance, PROVENANCE_LOCAL_UPSTREAM);
    assert!(
        preserved_digests(&config)
            .unwrap()
            .contains(&digest(b"weights"))
    );
    let again = adopt(&config, &plan, &download, true, &mut |_, _, _, _| {}).unwrap();
    let Outcome::Recorded(moved) = again else {
        panic!("expected idempotent adoption");
    };
    assert!(moved.moved);
    assert!(!download.join("LICENSE").exists());
    assert!(adopted.path.join("LICENSE").exists());
}

#[test]
fn mismatch_names_the_file_and_interruption_rolls_forward() {
    let (dir, config) = setup();
    let sample = sample(true);
    let download = sample.download.clone();
    let plan = stored(&config, &sample);
    let mut flipped = fs::read(download.join("model.safetensors")).unwrap();
    flipped[0] = b'W';
    fs::write(download.join("model.safetensors"), &flipped).unwrap();
    let mismatch = adopt(&config, &plan, &download, false, &mut |_, _, _, _| {}).unwrap();
    let Outcome::Mismatch(report) = mismatch else {
        panic!("expected a verification failure");
    };
    assert!(!report.ok);
    assert!(report.message.contains("model.safetensors"));
    assert!(status(&config).unwrap().preserved.is_empty());
    let volume = config.volumes[0].path.clone();
    assert!(!volume.join(".modelprepper-adopt").exists());
    assert!(!volume.join("preserved").exists());

    fs::write(download.join("model.safetensors"), b"weights").unwrap();
    let error = adopt_stopping(
        &config,
        &plan,
        &download,
        false,
        &mut |_, _, _, _| {},
        Some(1),
    )
    .unwrap_err();
    assert_eq!(error.code, "adopt_interrupted");
    assert!(volume.join(".modelprepper-adopt").join(&plan).exists());
    assert!(!publish_dir(&volume, "example/model", COMMIT).exists());
    let Outcome::Recorded(resumed) =
        adopt(&config, &plan, &download, false, &mut |_, _, _, _| {}).unwrap()
    else {
        panic!("resume should publish");
    };
    assert!(!volume.join(".modelprepper-adopt").join(&plan).exists());
    assert_eq!(
        fs::read(resumed.path.join("config.json")).unwrap(),
        br#"{"model_type":"fixture"}"#
    );
    let _ = dir;
}

#[test]
fn missing_license_evidence_is_not_adopted() {
    let (_dir, config) = setup();
    let unreviewed = sample(false);
    let download = unreviewed.download.clone();
    let plan = stored(&config, &unreviewed);
    assert_eq!(
        adopt(&config, &plan, &download, false, &mut |_, _, _, _| {})
            .unwrap_err()
            .code,
        "license_needs_review"
    );
    assert!(status(&config).unwrap().preserved.is_empty());
    fs::remove_file(download.join("config.json")).unwrap();
    let matched = sample(true);
    let download = matched.download.clone();
    let plan = stored(&config, &matched);
    fs::remove_file(download.join("config.json")).unwrap();
    let Outcome::Mismatch(report) =
        adopt(&config, &plan, &download, false, &mut |_, _, _, _| {}).unwrap()
    else {
        panic!("missing shard should be reported");
    };
    assert!(report.message.contains("config.json missing"));
}

#[test]
fn schema_upgrade_keeps_custody_available() {
    let (_dir, config) = setup();
    let catalog = super::super::open_catalog(&config, false).unwrap();
    catalog
        .db
        .execute_batch("DROP TABLE custody; PRAGMA user_version=2;")
        .unwrap();
    drop(catalog);
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn move_retry_preserves_changed_source_and_all_other_files() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    fs::write(sample.download.join("model.safetensors"), b"CHANGED").unwrap();
    assert!(adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {}).is_err());
    assert_eq!(
        fs::read(sample.download.join("model.safetensors")).unwrap(),
        b"CHANGED"
    );
    assert!(sample.download.join("LICENSE").exists());
}

#[test]
fn move_retry_rejects_the_published_tree_as_source() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let Outcome::Recorded(copy) = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap() else {
        panic!("copy");
    };
    assert!(adopt(&config, &plan, &copy.path, true, &mut |_, _, _, _| {}).is_err());
    assert_eq!(
        fs::read(copy.path.join("model.safetensors")).unwrap(),
        b"weights"
    );
}

#[test]
fn confirmed_copy_freezes_selection_before_staging_and_on_retry() {
    let (_dir, config) = setup();
    let mut sample = sample(true);
    with_optional(&mut sample, "README.md", b"optional", false);
    let plan = stored(&config, &sample);
    let check = || {
        super::verify_local(&config, &plan, &sample.download)
            .unwrap()
            .selected
    };
    let copy = |selected: &[String]| super::copy_local(&config, &plan, &sample.download, selected);
    let initial = check();
    let optional = sample.download.join("README.md");
    fs::write(&optional, b"optional").unwrap();
    assert_eq!(copy(&initial).unwrap_err().code, "selection_changed");
    assert!(status(&config).unwrap().preserved.is_empty());
    assert!(!config.volumes[0].path.join(".modelprepper-adopt").exists());
    let current = check();
    let Outcome::Recorded(result) = copy(&current).unwrap() else {
        panic!()
    };
    assert!(!result.moved && optional.exists());
    assert_eq!(
        fs::read(result.path.join("README.md")).unwrap(),
        b"optional"
    );
    fs::remove_file(optional).unwrap();
    for selection in [&initial, &current] {
        assert_eq!(copy(selection).unwrap_err().code, "selection_changed");
    }
}

#[test]
fn adoption_respects_cumulative_storage_limit_before_copying() {
    let (_dir, mut config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let selected = super::verify_local(&config, &plan, &sample.download)
        .unwrap()
        .selected;
    let size: u64 = sample
        .inventory
        .files
        .iter()
        .filter(|file| selected.contains(&file.path))
        .map(|f| f.size_bytes)
        .sum();
    let external = tempfile::tempdir().unwrap();
    let root = external.path().canonicalize().unwrap();
    fs::write(root.join("file"), b"baseline").unwrap();
    let label = &config.volumes[0].label;
    crate::vault::import_baseline(&config, &root, "example/prior", COMMIT, label).unwrap();
    config.storage.max_stored_bytes = size;
    let err = super::copy_local(&config, &plan, &sample.download, &selected).unwrap_err();
    assert_eq!(err.code, "storage_ceiling_reached");
    assert_eq!(status(&config).unwrap().preserved.len(), 1);
}

#[cfg(unix)]
#[test]
fn license_fifo_is_rejected_before_opening() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let license = sample.download.join("LICENSE");
    fs::remove_file(&license).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&license)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        adopt(
            &config,
            &plan,
            &sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .is_err()
    );
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn move_retry_resumes_partial_cleanup_without_touching_extra_files() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    fs::remove_file(sample.download.join("LICENSE")).unwrap();
    fs::write(sample.download.join("personal.txt"), b"keep").unwrap();
    for _ in 0..2 {
        assert!(matches!(
            adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {}).unwrap(),
            Outcome::Recorded(_)
        ));
    }
    assert!(!sample.download.join("model.safetensors").exists());
    assert_eq!(
        fs::read(sample.download.join("personal.txt")).unwrap(),
        b"keep"
    );
}

#[test]
fn move_preserves_source_changed_after_staging_started() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let mut weight_updates = 0;
    let result = adopt(
        &config,
        &plan,
        &sample.download,
        true,
        &mut |_phase, path, _, _| {
            if path == "model.safetensors" {
                weight_updates += 1;
                if weight_updates == 3 {
                    fs::write(sample.download.join(path), b"CHANGED").unwrap();
                }
            }
        },
    );
    assert_eq!(result.unwrap_err().code, "source_remove_failed");
    assert_eq!(
        fs::read(sample.download.join("model.safetensors")).unwrap(),
        b"CHANGED"
    );
    assert!(sample.download.join("LICENSE").exists());
    assert_eq!(
        fs::read(
            publish_dir(&config.volumes[0].path, "example/model", COMMIT)
                .join(super::selection_id(
                    &sample.inventory.layout,
                    &["config.json", "LICENSE", "model.safetensors"]
                ))
                .join("model.safetensors")
        )
        .unwrap(),
        b"weights"
    );
}

#[test]
fn source_must_not_overlap_any_managed_root() {
    let (dir, mut config) = setup();
    let other = fs::canonicalize(dir.path()).unwrap().join("other-volume");
    fs::create_dir(&other).unwrap();
    config.volumes.push(crate::config::Volume {
        label: "other".into(),
        path: other.clone(),
    });
    for path in [
        &config.catalog_path,
        &config.volumes[0].path,
        &other,
        &fs::canonicalize(dir.path()).unwrap(),
    ] {
        assert_eq!(
            super::checked_source(&config, path).unwrap_err().code,
            "overlapping_vault_paths"
        );
    }
    let file = dir.path().join("regular-file");
    fs::write(&file, b"x").unwrap();
    assert_eq!(
        super::checked_source(&config, &file).unwrap_err().code,
        "unsafe_path"
    );
}

#[test]
fn missing_managed_directory_inside_the_source_still_overlaps() {
    let (dir, mut config) = setup();
    let root = fs::canonicalize(dir.path()).unwrap();
    let source = root.join("incoming");
    fs::create_dir(&source).unwrap();
    let missing = source.join("offline-volume");
    assert!(!missing.exists());
    let text = missing.to_string_lossy();
    config.volumes.push(crate::config::Volume {
        label: "offline".into(),
        path: std::path::PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text.as_ref())),
    });
    assert_eq!(
        super::checked_source(&config, &source).unwrap_err().code,
        "overlapping_vault_paths"
    );
}

#[test]
fn oversized_and_corrupt_license_evidence_is_rejected() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let license = sample.download.join("LICENSE");
    let file = fs::OpenOptions::new().write(true).open(&license).unwrap();
    file.set_len(8 * 1024 * 1024 * 1024).unwrap();
    drop(file);
    assert_eq!(
        adopt(
            &config,
            &plan,
            &sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "evidence_mismatch"
    );
    fs::write(&license, b"UPSTREAM LICENSE TEXT").unwrap();
    assert_eq!(
        adopt(
            &config,
            &plan,
            &sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "evidence_mismatch"
    );
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[cfg(unix)]
#[test]
fn linked_evidence_and_retry_ancestors_are_not_followed() {
    use std::os::unix::fs::symlink;
    let (_dir, config) = setup();
    let mut sample = sample(true);
    // A reviewed nested path lets the retry exercise an ancestor link.
    fs::create_dir(sample.download.join("nested")).unwrap();
    fs::rename(
        sample.download.join("model.safetensors"),
        sample.download.join("nested/model.safetensors"),
    )
    .unwrap();
    sample.inventory.files[2].path = "nested/model.safetensors".into();
    let plan = stored(&config, &sample);
    adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    let outside = sample._dir.path().join("outside");
    fs::rename(sample.download.join("nested"), &outside).unwrap();
    symlink(&outside, sample.download.join("nested")).unwrap();
    assert_eq!(
        adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {})
            .unwrap_err()
            .code,
        "unsafe_path"
    );
    assert_eq!(
        fs::read(outside.join("model.safetensors")).unwrap(),
        b"weights"
    );
    assert!(sample.download.join("LICENSE").exists());

    let sample = self::sample(true);
    let license = sample.download.join("LICENSE");
    let original = sample._dir.path().join("original-license");
    fs::rename(&license, &original).unwrap();
    symlink(&original, &license).unwrap();
    // Use a fresh vault so the first-publication evidence path is exercised.
    let (_fresh, config) = setup();
    let plan = stored(&config, &sample);
    assert_eq!(
        adopt(
            &config,
            &plan,
            &sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "unsafe_path"
    );
}

#[test]
fn manifest_does_not_hash_through_a_linked_ancestor() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    let bytes = b"outside weights";
    fs::write(outside.join("model.safetensors"), bytes).unwrap();
    let published = root.join("published");
    fs::create_dir(&published).unwrap();
    point_directory(&published.join("nested"), &outside);
    let file = source_file(
        "nested/model.safetensors",
        bytes,
        Role::Weight,
        HashAlgorithm::Sha256,
    );
    let error = super::manifest_from_tree(&published, &[file]).unwrap_err();
    assert_eq!(error.code, "unsafe_path");
    assert_eq!(fs::read(outside.join("model.safetensors")).unwrap(), bytes);
}

#[cfg(windows)]
#[test]
fn retry_does_not_follow_windows_junctions() {
    let (_dir, config) = setup();
    let mut sample = sample(true);
    let nested = sample.download.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::rename(
        sample.download.join("model.safetensors"),
        nested.join("model.safetensors"),
    )
    .unwrap();
    sample.inventory.files[2].path = "nested/model.safetensors".into();
    let plan = stored(&config, &sample);
    adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    let outside = sample._dir.path().join("outside");
    fs::rename(&nested, &outside).unwrap();
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&nested)
            .arg(&outside)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {})
            .unwrap_err()
            .code,
        "unsafe_path"
    );
    assert_eq!(
        fs::read(outside.join("model.safetensors")).unwrap(),
        b"weights"
    );
    assert!(sample.download.join("LICENSE").exists());
    fs::remove_dir(&nested).unwrap();
}

fn with_optional(sample: &mut Sample, path: &str, bytes: &[u8], present: bool) {
    if present {
        fs::write(sample.download.join(path), bytes).unwrap();
    }
    let mut file = source_file(path, bytes, Role::Documentation, HashAlgorithm::GitSha1);
    file.required = false;
    sample.inventory.files.push(file);
}

fn point_directory(link: &std::path::Path, target: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap();
        assert!(status.success(), "junction creation failed");
    }
}

fn manifest_for(config: &Config, plan: &str) -> String {
    let catalog = super::super::open_catalog(config, false).unwrap();
    catalog
        .db
        .query_row(
            "SELECT manifest FROM custody WHERE plan_id = ?1",
            [plan],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn absent_optional_files_stay_out_of_the_copy_manifest_and_move() {
    let (dir, config) = setup();
    let mut sample = sample(true);
    with_optional(&mut sample, "README.md", b"optional readme", false);
    let mut weight = source_file(
        "extra.safetensors",
        b"optional-weight",
        Role::Weight,
        HashAlgorithm::Sha256,
    );
    weight.required = false;
    sample.inventory.files.push(weight);
    let plan = stored(&config, &sample);
    let Outcome::Recorded(adopted) = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap() else {
        panic!("optional absence should still adopt");
    };
    assert_eq!(
        adopted.excluded,
        vec!["README.md".to_owned(), "extra.safetensors".to_owned()]
    );
    assert_eq!(adopted.file_count, 3);
    assert!(!adopted.path.join("README.md").exists());
    assert!(!adopted.path.join("extra.safetensors").exists());
    assert_eq!(
        fs::read(adopted.path.join("model.safetensors")).unwrap(),
        b"weights"
    );
    let manifest = manifest_for(&config, &plan);
    assert!(!manifest.contains("README.md"));
    assert!(!manifest.contains("extra.safetensors"));
    assert!(manifest.contains("model.safetensors"));
    assert!(manifest.contains("LICENSE"));
    let text = crate::present::render_adoption(&adopted, false, 80);
    assert!(
        text.lines().all(|line| line.chars().count() <= 80),
        "{text}"
    );
    assert!(text.starts_with("preserved"));
    assert!(text.contains("SHA-256 matched upstream"));
    assert!(text.contains("text kept with the copy"));
    assert!(text.contains(PROVENANCE_LOCAL_UPSTREAM));
    assert!(!text.contains('\u{1b}'));
    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
    let listed = crate::cli::execute_in(
        crate::cli::Cli {
            help: None,
            pretty: false,
            json: false,
            quiet: true,
            color: crate::cli::ColorMode::Never,
            command: crate::cli::Command::LocalCopies(crate::cli::LocalCopiesCommand::Adopt {
                config: config_path,
                plan: plan.clone(),
                path: sample.download.clone(),
                move_source: false,
                copy: true,
                dedup: false,
            }),
        },
        crate::cli::View {
            text: true,
            json: false,
            color: false,
            stderr_terminal: false,
            columns: 80,
        },
    )
    .unwrap();
    match listed {
        crate::cli::CommandOutput::Text { body, ok } => {
            assert!(ok);
            assert!(body.contains("preserved"));
            assert!(body.contains("README.md"));
        }
        other => panic!("expected text receipt, got {other:?}"),
    }
    assert!(matches!(
        adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {}).unwrap(),
        Outcome::Recorded(_)
    ));
    assert!(!sample.download.join("model.safetensors").exists());
}

#[test]
fn present_optional_files_are_copied_and_damage_does_not_publish() {
    let (_dir, config) = setup();
    let mut sample = sample(true);
    with_optional(&mut sample, "README.md", b"optional readme", true);
    let plan = stored(&config, &sample);
    let Outcome::Recorded(adopted) = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap() else {
        panic!("present optional file should be copied");
    };
    assert!(adopted.excluded.is_empty());
    assert_eq!(adopted.file_count, 4);
    assert_eq!(
        fs::read(adopted.path.join("README.md")).unwrap(),
        b"optional readme"
    );
    assert!(manifest_for(&config, &plan).contains("README.md"));

    fs::remove_file(adopted.path.join("README.md")).unwrap();
    let error = adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {}).unwrap_err();
    assert_eq!(error.code, "destination_conflict");
    assert!(error.message.contains("recorded custody manifest"));
    assert!(sample.download.join("README.md").exists());
    assert!(sample.download.join("model.safetensors").exists());
    assert!(manifest_for(&config, &plan).contains("README.md"));

    let (_dir, config) = setup();
    let mut sample = self::sample(true);
    with_optional(&mut sample, "README.md", b"optional readme", true);
    fs::write(sample.download.join("README.md"), b"DAMAGED").unwrap();
    let plan = stored(&config, &sample);
    let outcome = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    let Outcome::Mismatch(report) = outcome else {
        panic!("damaged optional file must not publish");
    };
    assert!(!report.ok);
    assert!(report.message.contains("README.md"));
    assert!(!publish_dir(&config.volumes[0].path, "example/model", COMMIT).exists());
    let text = crate::present::render_verification(&report, false, 80);
    assert!(text.contains("mismatch"));
    assert!(!text.contains("preserved"));

    fs::write(sample.download.join("README.md"), b"optional readme").unwrap();
    fs::remove_file(sample.download.join("model.safetensors")).unwrap();
    let outcome = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    let Outcome::Mismatch(report) = outcome else {
        panic!("missing required file must not publish");
    };
    assert!(report.message.contains("model.safetensors missing"));
    assert!(!publish_dir(&config.volumes[0].path, "example/model", COMMIT).exists());
}

#[test]
fn preserved_directory_link_is_not_published() {
    let (dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    point_directory(&config.volumes[0].path.join("preserved"), &outside);
    let error = adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {}).unwrap_err();
    assert_eq!(error.code, "unsafe_vault_path");
    assert!(sample.download.join("model.safetensors").exists());
    assert!(sample.download.join("LICENSE").exists());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn leftover_partial_is_not_published() {
    let (_dir, config) = setup();
    let mut sample = sample(true);
    with_optional(&mut sample, "README.md", b"optional readme", true);
    let plan = stored(&config, &sample);
    let volume = config.volumes[0].path.clone();
    let error = adopt_stopping(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
        Some(1),
    )
    .unwrap_err();
    assert_eq!(error.code, "adopt_interrupted");
    let staging = volume.join(".modelprepper-adopt").join(&plan);
    fs::write(staging.join("README.md.partial"), b"partial-bytes").unwrap();
    fs::remove_file(sample.download.join("README.md")).unwrap();
    let Outcome::Recorded(adopted) = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap() else {
        panic!("resume should publish the frozen set without the partial");
    };
    assert!(!adopted.path.join("README.md").exists());
    assert!(!adopted.path.join("README.md.partial").exists());
    assert_eq!(
        fs::read(adopted.path.join("model.safetensors")).unwrap(),
        b"weights"
    );
    let manifest = manifest_for(&config, &plan);
    assert!(!manifest.contains("partial"));
    assert!(!manifest.contains("README.md"));
}

#[test]
fn unplugged_disk_keeps_historical_coverage_without_claiming_the_bytes() {
    let (dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    assert!(matches!(
        adopt(
            &config,
            &plan,
            &sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap(),
        Outcome::Recorded(_)
    ));
    let digests = preserved_digests(&config).unwrap();
    assert!(digests.len() >= 3);
    let volume = config.volumes[0].path.clone();
    fs::rename(&volume, dir.path().join("unplugged")).unwrap();
    let reported = status(&config).unwrap();
    assert_eq!(reported.volumes[0].state, "offline");
    assert_eq!(reported.preserved.len(), 1);
    assert_eq!(preserved_digests(&config).unwrap(), digests);
    let digest = digests.iter().next().unwrap();
    let store = dir.path().join("ollama");
    let model = store.join("manifests/registry.ollama.ai/library/kept");
    fs::create_dir_all(&model).unwrap();
    fs::write(
        model.join("latest"),
        format!(
            r#"{{"schemaVersion":2,"config":{{"mediaType":"application/octet-stream","digest":"sha256:{digest}","size":4}},"layers":[]}}"#
        ),
    )
    .unwrap();
    let inventory =
        crate::runtime::inventory(std::slice::from_ref(&store), Some(&digests)).unwrap();
    assert_eq!(inventory.models[0].coverage, "all_components_recorded");
    assert_eq!(inventory.models[0].preserved, Some(true));
    assert!(inventory.note.contains("not a fresh hash"));
    assert!(!volume.join("preserved").exists());
}

#[test]
fn intake_respects_free_reserve_and_keeps_the_source() {
    let (_dir, mut config) = setup();
    config.storage.min_free_bytes = fs4::available_space(&config.volumes[0].path)
        .unwrap()
        .saturating_add(64 * 1024 * 1024 * 1024);
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let error = adopt(&config, &plan, &sample.download, true, &mut |_, _, _, _| {}).unwrap_err();
    assert_eq!(error.code, "insufficient_space");
    assert!(sample.download.join("LICENSE").is_file());
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn intake_rechecks_the_disk_after_hashing_the_source() {
    let (_dir, config) = setup();
    let volume = &config.volumes[0].path;
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let mut detached = false;
    let result = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |phase, _, _, _| {
            if phase == "verifying" && !detached {
                fs::rename(volume, volume.with_extension("detached")).unwrap();
                fs::create_dir(volume).unwrap();
                detached = true;
            }
        },
    );
    assert_eq!(result.unwrap_err().code, "volume_unavailable");
    assert_eq!(fs::read_dir(volume).unwrap().count(), 0);
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn a_volume_marker_change_before_recording_keeps_the_move_source() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let marker = config.volumes[0].path.join(crate::vault::MARKER);
    let error = adopt(
        &config,
        &plan,
        &sample.download,
        true,
        &mut |phase, _, _, _| {
            if phase == "recording" {
                fs::rename(&marker, marker.with_extension("offline")).unwrap();
            }
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "volume_unavailable");
    assert!(sample.download.join("model.safetensors").is_file());
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn a_local_adoption_recovers_from_its_replica_with_its_original_provenance() {
    use crate::vault::{rebuild, replica, verify_sealed};
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let mut config = Config::default_for(root.join("catalog"), root.join("primary"));
    config.storage.min_free_bytes = 1024 * 1024;
    config.volumes.push(crate::config::Volume {
        label: "secondary".into(),
        path: root.join("secondary"),
    });
    initialize(&config).unwrap();
    let mut sample = sample(true);
    with_optional(&mut sample, "README.md", b"not adopted", false);
    let plan = stored(&config, &sample);
    let Outcome::Recorded(adopted) = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap() else {
        panic!("expected a recorded adoption")
    };
    // An optional file supplied later is outside the frozen custody manifest.
    fs::write(adopted.path.join("README.md"), b"not adopted").unwrap();
    fs::write(adopted.path.join("model.safetensors"), b"changed").unwrap();
    assert_eq!(
        replica(&config, &plan, "secondary").unwrap_err().code,
        "hash_mismatch"
    );
    assert!(status(&config).unwrap().replicas.is_empty());
    fs::write(adopted.path.join("model.safetensors"), b"weights").unwrap();
    let backup = replica(&config, &plan, "secondary").unwrap();
    assert!(!adopted.path.join("modelprepper-bundle.json").exists());
    assert!(!backup.path.join("README.md").exists());
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(backup.path.join("modelprepper-bundle.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["bundle_id"], plan);
    assert_eq!(manifest["provenance"], PROVENANCE_LOCAL_UPSTREAM);
    assert_eq!(manifest["excluded"], serde_json::json!(["README.md"]));
    assert!(
        manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|file| file["upstream_hash"].is_object())
    );
    assert_eq!(
        replica(&config, &plan, "secondary").unwrap().path,
        backup.path
    );
    assert_eq!(status(&config).unwrap().replicas.len(), 1);

    let mut changed_metadata = manifest.clone();
    changed_metadata["rights"]["license_id"] = serde_json::json!("changed");
    let backup_manifest = backup.path.join("modelprepper-bundle.json");
    let original = fs::read(&backup_manifest).unwrap();
    fs::write(
        &backup_manifest,
        serde_json::to_vec(&changed_metadata).unwrap(),
    )
    .unwrap();
    assert!(replica(&config, &plan, "secondary").is_err());
    fs::write(&backup_manifest, original).unwrap();

    // A provenance-free manifest beside the adopted payload cannot rewrite its identity.
    let mut incomplete_bundle = manifest;
    incomplete_bundle
        .as_object_mut()
        .unwrap()
        .remove("provenance");
    fs::write(
        adopted.path.join("modelprepper-bundle.json"),
        serde_json::to_vec(&incomplete_bundle).unwrap(),
    )
    .unwrap();
    assert!(replica(&config, &plan, "secondary").is_err());

    fs::rename(&config.catalog_path, root.join("unavailable-catalog")).unwrap();
    fs::rename(&config.volumes[0].path, root.join("unavailable-primary")).unwrap();
    config.catalog_path = root.join("recovery");
    config.volumes.remove(0);
    config.storage.default_volume = "secondary".into();
    let recovered = rebuild(&config).unwrap();
    assert!(!recovered.approvals_transferred && !recovered.transfer_authorized);
    assert_eq!((recovered.custody_count, recovered.replica_count), (1, 0));
    assert_eq!(
        status(&config).unwrap().preserved[0].provenance,
        PROVENANCE_LOCAL_UPSTREAM
    );
    assert!(verify_sealed(&config, &plan).unwrap().matched);
}

/// Adoption copies exactly the review's selected set, the set a fetch of the same
/// plan seals. Pickle weights, repository code, and native libraries in the
/// source folder are never opened or copied and are reported as excluded.
#[test]
fn adoption_copies_only_the_planned_set_and_excludes_pickle_and_code() {
    let (_dir, config) = setup();
    let mut sample = sample(true);
    let unselected: [(&str, &[u8], Role); 5] = [
        ("pytorch_model.bin", b"pickle", Role::Other),
        ("training_args.pt", b"pickle", Role::Other),
        ("configuration_x.py", b"import os\n", Role::Other),
        ("kernel.so", b"\x7fELF", Role::Other),
        ("scripts/RUN.PY", b"import os\n", Role::RepositoryCode),
    ];
    fs::create_dir(sample.download.join("scripts")).unwrap();
    for (path, bytes, role) in unselected {
        fs::write(sample.download.join(path), bytes).unwrap();
        let mut file = source_file(path, bytes, role, HashAlgorithm::GitSha1);
        file.required = false;
        sample.inventory.files.push(file);
    }
    sample.inventory.files.sort_by(|a, b| a.path.cmp(&b.path));
    let plan = stored(&config, &sample);
    let review = crate::vault::show_proposal(&config, &plan).unwrap().review;
    let mut planned: Vec<String> = review
        .selected_files
        .iter()
        .map(|file| file.path.clone())
        .collect();
    planned.sort();
    assert_eq!(planned, ["LICENSE", "config.json", "model.safetensors"]);
    let Outcome::Recorded(adopted) = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap() else {
        panic!("expected adoption");
    };
    for (path, _, _) in unselected {
        assert!(!adopted.path.join(path).exists(), "{path} was copied");
        assert!(adopted.excluded.iter().any(|item| item == path), "{path}");
        assert!(sample.download.join(path).exists());
    }
    assert!(!adopted.path.join("scripts").exists());
    assert_eq!(adopted.file_count, planned.len());
    let manifest: Vec<serde_json::Value> =
        serde_json::from_str(&manifest_for(&config, &plan)).unwrap();
    let mut recorded: Vec<String> = manifest
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_owned())
        .collect();
    recorded.sort();
    assert_eq!(recorded, planned);
    let mut on_disk: Vec<String> = fs::read_dir(&adopted.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "modelprepper-bundle.json")
        .collect();
    on_disk.sort();
    assert_eq!(on_disk, planned);
}

/// A review whose plan selects no weight (here a GGUF release under the
/// safetensors profile) is not adopted as a license-only copy.
#[test]
fn a_review_without_a_selected_weight_is_not_adopted() {
    let (dir, config) = setup();
    let mut sample = sample(true);
    fs::remove_file(sample.download.join("model.safetensors")).unwrap();
    sample
        .inventory
        .files
        .retain(|file| file.path != "model.safetensors");
    fs::write(sample.download.join("model-Q4_K_M.gguf"), b"quant").unwrap();
    sample.inventory.files.push(source_file(
        "model-Q4_K_M.gguf",
        b"quant",
        Role::Weight,
        HashAlgorithm::Sha256,
    ));
    let plan = stored(&config, &sample);
    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
    let cli = <crate::cli::Cli as clap::Parser>::parse_from([
        "modelprepper",
        "--quiet",
        "verify-local",
        "--config",
        config_path.to_str().unwrap(),
        "--plan",
        &plan,
        "--path",
        sample.download.to_str().unwrap(),
    ]);
    let refusal = crate::cli::execute(cli).unwrap_err();
    assert_eq!(refusal.code, "no_selected_weights");
    let error = adopt(
        &config,
        &plan,
        &sample.download,
        false,
        &mut |_, _, _, _| {},
    )
    .unwrap_err();
    assert_eq!(error.code, "no_selected_weights");
    assert!(status(&config).unwrap().preserved.is_empty());
    assert!(sample.download.join("model-Q4_K_M.gguf").exists());
}

#[test]
fn two_local_quants_retry_and_rebuild_independently() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let mut config = Config::default_for(root.join("catalog"), root.join("primary"));
    config.storage.min_free_bytes = 1024 * 1024;
    config.volumes.push(crate::config::Volume {
        label: "secondary".into(),
        path: root.join("secondary"),
    });
    initialize(&config).unwrap();
    let mut sample = sample(true);
    sample.inventory.layout = "gguf-v1".into();
    sample.inventory.files.retain(|f| f.role == Role::License);
    let names = ["model-Q4_K_M.gguf", "model-Q8_0.gguf"];
    for name in names {
        fs::write(sample.download.join(name), name).unwrap();
        sample.inventory.files.push(source_file(
            name,
            name.as_bytes(),
            Role::Weight,
            HashAlgorithm::Sha256,
        ));
    }
    let plans = names.map(|name| {
        stored_with(
            &config,
            &sample,
            &crate::config::FileChoice {
                profile: Some("selected-gguf-v1".into()),
                select: vec![name.into()],
            },
        )
    });
    for i in [0, 1, 0, 1] {
        let name = names[i];
        let Outcome::Recorded(copy) = adopt(
            &config,
            &plans[i],
            &sample.download,
            false,
            &mut |_, _, _, _| {},
        )
        .unwrap() else {
            panic!("selected quant did not match")
        };
        let mut custody = crate::vault::verify_sealed(&config, &plans[i]).unwrap();
        assert!(custody.matched);
        let bytes = custody.verified_payload_bytes.unwrap();
        custody.compare_storage(bytes);
        assert_eq!(custody.storage_fit, "fits");
        assert_eq!(custody.memory_fit, "unknown");
        assert_eq!(custody.offline_task, "untested");
        assert_eq!(custody.readiness_profile, "unsupported_gguf");
        let text = crate::present::render_sealed(&custody, false, 80);
        for expected in ["fits against", "unsupported (GGUF)", "untested", name] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("task_passed"));
        custody.compare_storage(bytes - 1);
        assert_eq!(custody.storage_fit, "too_large");
        let id = super::selection_id("gguf-v1", &["LICENSE", name]);
        assert_eq!(
            copy.path,
            publish_dir(&config.volumes[0].path, "example/model", COMMIT).join(id)
        );
        assert_eq!(fs::read(copy.path.join(name)).unwrap(), name.as_bytes());
        assert!(!copy.path.join(names[1 - i]).exists());
        let backup = crate::vault::replica(&config, &plans[i], "secondary").unwrap();
        assert!(!backup.path.join(names[1 - i]).exists());
    }
    assert_eq!(status(&config).unwrap().preserved.len(), 2);
    fs::remove_file(config.catalog_path.join("catalog.sqlite3")).unwrap();
    crate::vault::rebuild(&config).unwrap();
    let recovered = status(&config).unwrap();
    assert_eq!(recovered.preserved.len(), 2);
    assert!(
        recovered
            .preserved
            .iter()
            .all(|row| row.provenance == PROVENANCE_LOCAL_UPSTREAM)
    );
}

#[test]
fn legacy_adoption_retries_in_place_and_rejects_a_redirected_catalog_path() {
    let (_dir, config) = setup();
    let sample = sample(true);
    let plan = stored(&config, &sample);
    let run = |moving| {
        adopt(
            &config,
            &plan,
            &sample.download,
            moving,
            &mut |_, _, _, _| {},
        )
    };
    let Outcome::Recorded(copy) = run(false).unwrap() else {
        panic!("copy failed")
    };
    let volume = &config.volumes[0].path;
    let legacy = publish_dir(volume, "example/model", COMMIT);
    let temp = volume.join("legacy-fixture");
    fs::rename(&copy.path, &temp).unwrap();
    fs::remove_dir(&legacy).unwrap();
    fs::rename(&temp, &legacy).unwrap();
    let set_path = |path: &str| {
        let catalog = super::super::open_catalog(&config, false).unwrap();
        assert_eq!(
            catalog
                .db
                .execute(
                    "UPDATE custody SET relative_dir=?1 WHERE plan_id=?2",
                    rusqlite::params![path, &plan]
                )
                .unwrap(),
            1
        );
    };
    set_path("../download");
    assert_eq!(run(true).unwrap_err().code, "destination_conflict");
    assert!(sample.download.join("model.safetensors").exists());
    set_path(&super::relative_dir("example/model", COMMIT));
    let Outcome::Recorded(retry) = run(true).unwrap() else {
        panic!("retry failed")
    };
    assert_eq!(retry.path, legacy);
    assert!(!sample.download.join("model.safetensors").exists());
    assert_eq!(
        fs::read(legacy.join("model.safetensors")).unwrap(),
        b"weights"
    );
}

#[test]
fn adopt_preflight_and_helper_guards_cover_rejections_and_mismatches() {
    use crate::inventory::UpstreamHash;
    use crate::vault::{Decision, decide};

    let (dir, config) = setup();

    // Rejected proposal cannot be adopted.
    let mut sample_rejected = sample(true);
    sample_rejected.inventory.source.resolved_revision = "b".repeat(40);
    let rejected_plan = stored(&config, &sample_rejected);
    decide(&config, &rejected_plan, Decision::Rejected).unwrap();
    assert_eq!(
        adopt(
            &config,
            &rejected_plan,
            &sample_rejected.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "proposal_rejected"
    );

    // Unreviewed license and incomplete inventory are refused.
    let sample_unreviewed = sample(false);
    let unreviewed_plan = stored(&config, &sample_unreviewed);
    assert_eq!(
        adopt(
            &config,
            &unreviewed_plan,
            &sample_unreviewed.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "license_needs_review"
    );

    let mut sample_incomplete = sample(true);
    sample_incomplete.inventory.source.resolved_revision = "c".repeat(40);
    sample_incomplete.inventory.complete = false;
    let incomplete_plan = stored(&config, &sample_incomplete);
    assert_eq!(
        adopt(
            &config,
            &incomplete_plan,
            &sample_incomplete.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "incomplete_inventory"
    );

    // Duplicate selection on another plan_id is refused; offline volume fails closed.
    let first_sample = sample(true);
    let first_plan = stored(&config, &first_sample);
    assert!(matches!(
        adopt(
            &config,
            &first_plan,
            &first_sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap(),
        Outcome::Recorded(_)
    ));
    let mut second_config = config.clone();
    second_config.storage.min_free_bytes += 1;
    let second_sample = sample(true);
    let second_plan = stored(&second_config, &second_sample);
    assert_ne!(first_plan, second_plan);
    assert!(
        adopt(
            &second_config,
            &second_plan,
            &second_sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .is_err()
    );

    let detached_vol = second_config.volumes[0].path.with_extension("detached");
    fs::rename(&second_config.volumes[0].path, &detached_vol).unwrap();
    assert_eq!(
        adopt(
            &second_config,
            &second_plan,
            &second_sample.download,
            false,
            &mut |_, _, _, _| {}
        )
        .unwrap_err()
        .code,
        "volume_unavailable"
    );
    fs::rename(&detached_vol, &second_config.volumes[0].path).unwrap();

    // checked_source rejects missing paths and non-directory files.
    let missing_src = dir.path().join("no-such-source");
    assert_eq!(
        super::checked_source(&config, &missing_src)
            .unwrap_err()
            .code,
        "path_not_found"
    );
    let file_src = dir.path().join("not-a-dir.txt");
    fs::write(&file_src, b"abc").unwrap();
    assert_eq!(
        super::checked_source(&config, &file_src).unwrap_err().code,
        "unsafe_path"
    );

    // matched_digests distinguishes missing files, directories, wrong size, missing upstream_hash, and bad hash.
    let scratch = fs::canonicalize(dir.path()).unwrap().join("digests");
    fs::create_dir_all(&scratch).unwrap();
    let expected = b"hello-sha256";
    let sf = source_file("blob.bin", expected, Role::Weight, HashAlgorithm::Sha256);
    assert!(
        super::matched_digests(&scratch.join("absent.bin"), &sf)
            .unwrap()
            .is_none()
    );
    let subdir = scratch.join("subdir");
    fs::create_dir_all(&subdir).unwrap();
    assert!(super::matched_digests(&subdir, &sf).unwrap().is_none());
    let bad_len = scratch.join("short.bin");
    fs::write(&bad_len, b"hi").unwrap();
    assert!(super::matched_digests(&bad_len, &sf).unwrap().is_none());
    let bad_hash = scratch.join("wrong.bin");
    fs::write(&bad_hash, b"HELLO-SHA256").unwrap();
    assert!(super::matched_digests(&bad_hash, &sf).unwrap().is_none());
    let mut no_hash_sf = sf.clone();
    no_hash_sf.upstream_hash = None;
    let ok_file = scratch.join("good.bin");
    fs::write(&ok_file, expected).unwrap();
    assert_eq!(
        super::matched_digests(&ok_file, &no_hash_sf)
            .unwrap_err()
            .code,
        "missing_hash"
    );
    let git_sf = source_file(
        "notes.txt",
        b"hello-git",
        Role::Config,
        HashAlgorithm::GitSha1,
    );
    let git_file = scratch.join("notes.txt");
    fs::write(&git_file, b"hello-git").unwrap();
    assert!(
        super::matched_digests(&git_file, &git_sf)
            .unwrap()
            .is_some()
    );

    // discard_staging_extras removes nested stray files/dirs and rejects directory entries marked extra.
    let staging = scratch.join("staging");
    fs::create_dir_all(staging.join("nested/deep")).unwrap();
    fs::write(staging.join("nested/deep/stray.bin"), b"junk").unwrap();
    let make_extra = |rel: &str| crate::verify::Verification {
        schema_version: 1,
        mode: "verify_local",
        ok: false,
        repo_id: "example/model".into(),
        resolved_revision: COMMIT.into(),
        files: vec![crate::verify::VerifiedFile {
            path: rel.into(),
            status: "extra",
        }],
        selected: Vec::new(),
        excluded: Vec::new(),
        template_findings: Vec::new(),
        message: "extra".into(),
    };
    super::discard_staging_extras(&staging, &make_extra("nested/deep/stray.bin")).unwrap();
    assert!(!staging.join("nested").exists());
    fs::create_dir_all(staging.join("bad_dir")).unwrap();
    assert_eq!(
        super::discard_staging_extras(&staging, &make_extra("bad_dir"))
            .unwrap_err()
            .code,
        "unsafe_path"
    );

    // remove_sources refuses altered sources and treats already-deleted files as removed.
    let pub_dir = scratch.join("published");
    fs::create_dir_all(&pub_dir).unwrap();
    let rm_src = scratch.join("rm-src");
    fs::create_dir_all(&rm_src).unwrap();
    let rm_sf = source_file(
        "w.safetensors",
        b"weights",
        Role::Weight,
        HashAlgorithm::Sha256,
    );
    fs::write(pub_dir.join("w.safetensors"), b"weights").unwrap();
    fs::write(rm_src.join("w.safetensors"), b"tamper!").unwrap();
    assert_eq!(
        super::remove_sources(&rm_src, &pub_dir, std::slice::from_ref(&rm_sf))
            .unwrap_err()
            .code,
        "source_remove_failed"
    );
    fs::remove_file(rm_src.join("w.safetensors")).unwrap();
    super::remove_sources(&rm_src, &pub_dir, &[rm_sf]).unwrap();
    let _ = UpstreamHash {
        algorithm: HashAlgorithm::Sha256,
        value: digest(b""),
    };
}

#[test]
fn locator_declarations_do_not_authenticate_links_or_replace_local_byte_checks() {
    use serde_json::json;
    let (dir, config) = setup();
    let mut donor = sample(true);
    for shard in ["part-1.safetensors", "part-2.safetensors"] {
        fs::write(donor.download.join(shard), shard).unwrap();
        donor.inventory.files.push(source_file(
            shard,
            shard.as_bytes(),
            Role::Weight,
            HashAlgorithm::Sha256,
        ));
    }
    let plan = stored(&config, &donor);
    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
    let path = dir.path().join("manifest.json");
    let files:Vec<_>=donor.inventory.files.iter().map(|f|{
        let hash=f.upstream_hash.as_ref().unwrap();
        let kind=match hash.algorithm { HashAlgorithm::Sha256=>"sha256",HashAlgorithm::GitSha1=>"git_blob_sha1" };
        json!({"path":f.path,"size_bytes":f.size_bytes,"digest_kind":kind,"digest_value":hash.value})
    }).collect();
    let mut manifest = json!({"schema_version":1,"source_id":"openface","locator_uri":"https://a.invalid","witness_signature":"first","repo_id":"example/model","revision":COMMIT,"representation":"original","files":files});
    let compare = |m: &serde_json::Value| {
        fs::write(&path, m.to_string()).unwrap();
        crate::locator::qualify_file(&path, &config_path, Some(&plan)).unwrap()
    };
    let a = compare(&manifest);
    manifest["locator_uri"] = json!("https://b.invalid");
    manifest["witness_signature"] = json!("second");
    let b = compare(&manifest);
    assert_ne!(a.manifest_sha256, b.manifest_sha256);
    for report in [a, b] {
        assert_eq!(report.coverage, "complete_digest_match");
        assert_eq!(report.matched_files, 5);
        assert!(
            !report.network_contact
                && !report.transfer_authorized
                && !report.publisher_provenance_established
                && !report.offline_runtime_ready
        );
        let text = crate::present::render_locator_qualification(&report);
        assert!(text.contains(
            "All selected file declarations match. Recovery link and signature not verified."
        ));
        assert!(text.contains(&report.manifest_sha256));
        assert!(!text.contains(".invalid"));
    }
    for index in [0, 1, 3] {
        let mut incomplete = manifest.clone();
        incomplete["files"].as_array_mut().unwrap().remove(index);
        assert_eq!(compare(&incomplete).coverage, "partial");
    }
    assert!(crate::locator::qualify_file(&path, &config_path, Some(&"f".repeat(64))).is_err());
    let check = || {
        let cli = <crate::cli::Cli as clap::Parser>::parse_from([
            "modelprepper",
            "verify-local",
            "--config",
            config_path.to_str().unwrap(),
            "--plan",
            &plan,
            "--path",
            donor.download.to_str().unwrap(),
        ]);
        crate::cli::execute_in(
            cli,
            crate::cli::View {
                text: true,
                ..crate::cli::View::piped()
            },
        )
        .unwrap()
    };
    assert!(matches!(
        check(),
        crate::cli::CommandOutput::Text { ok: true, .. }
    ));
    fs::write(donor.download.join("part-1.safetensors"), b"changed").unwrap();
    assert!(matches!(
        check(),
        crate::cli::CommandOutput::Text { ok: false, .. }
    ));
    assert_eq!(compare(&manifest).coverage, "complete_digest_match");
    assert!(status(&config).unwrap().preserved.is_empty());
}

#[test]
fn adopt_with_dedup_reuses_same_volume_verified_donor_and_falls_back_on_damage() {
    let (_dir, config) = setup();
    let choice = crate::config::FileChoice::default();
    let first = sample(true);
    let plan1 = stored_with(&config, &first, &choice);
    let first_out = super::adopt_with_dedup(
        &config,
        &plan1,
        &first.download,
        false,
        true,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    let first_path = match first_out {
        Outcome::Recorded(a) => {
            assert_eq!(a.deduplicated_files, 0);
            a.path
        }
        Outcome::Mismatch(m) => panic!("unexpected mismatch: {m:?}"),
    };

    let mut second = sample(true);
    second.inventory.source.resolved_revision = "fedcba9876543210fedcba9876543210fedcba98".into();
    let plan2 = stored_with(&config, &second, &choice);
    let second_out = super::adopt_with_dedup(
        &config,
        &plan2,
        &second.download,
        false,
        true,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    let second_path = match second_out {
        Outcome::Recorded(a) => {
            assert!(a.deduplicated_files > 0);
            assert!(a.deduplicated_bytes > 0);
            a.path
        }
        Outcome::Mismatch(m) => panic!("unexpected mismatch: {m:?}"),
    };

    let weight = first_path.join("model.safetensors");
    let mut damaged = fs::read(&weight).unwrap();
    damaged[0] ^= 0xFF;
    fs::write(&weight, damaged).unwrap();
    let _ = fs::remove_file(second_path.join("model.safetensors"));
    let mut third = sample(true);
    third.inventory.source.resolved_revision = "1111111122222222333333334444444455555555".into();
    let plan3 = stored_with(&config, &third, &choice);
    let third_out = super::adopt_with_dedup(
        &config,
        &plan3,
        &third.download,
        false,
        true,
        &mut |_, _, _, _| {},
    )
    .unwrap();
    assert!(matches!(third_out, Outcome::Recorded(_)));
}
