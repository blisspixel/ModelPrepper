//! Linux observations under real journal, publication and retry boundaries.
//! Samples describe files present at that instant, never an allocation bound.
use super::*;
use std::os::unix::fs::MetadataExt;

#[derive(Default, Debug)]
struct Usage {
    logical: u64,
    allocated: u64,
}

fn usage(root: &Path) -> Usage {
    let mut sum = Usage::default();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        let part = if meta.is_dir() {
            usage(&path)
        } else {
            assert!(meta.is_file());
            Usage {
                logical: meta.len(),
                allocated: meta.blocks().checked_mul(512).unwrap(),
            }
        };
        sum.logical = sum.logical.checked_add(part.logical).unwrap();
        sum.allocated = sum.allocated.checked_add(part.allocated).unwrap();
    }
    sum
}

fn observe(config: &crate::Config, stage: &Path, phase: &str) -> (Usage, Usage) {
    let dest = &config.volumes[0].path;
    let shared = crate::filesystem::same_filesystem(stage, dest).unwrap();
    let staged = usage(stage);
    let destination = usage(dest);
    let catalog = usage(&config.catalog_path);
    let free = fs4::available_space(stage).unwrap();
    let dest_free = if shared {
        free
    } else {
        fs4::available_space(dest).unwrap()
    };
    println!(
        "{phase} shared={shared} stage={staged:?} volume={destination:?} catalog={catalog:?} stage_free={free} volume_free={dest_free}"
    );
    (staged, destination)
}

#[test]
fn workspace_lifecycle() {
    exercise(None);
    // Opt in to a second layout without relying on a particular mount in CI.
    if let Some(parent) = std::env::var_os("MODELPREPPER_TEST_STAGE_PARENT") {
        let temp = tempfile::tempdir_in(parent).unwrap();
        exercise(Some(&temp.path().canonicalize().unwrap()));
    }
}

fn exercise(separate: Option<&Path>) {
    let (_owner, config, default_stage) = setup();
    let stage = separate.map_or(default_stage, |path| path.join("stage"));
    fs::create_dir(&stage).unwrap();
    let volume = &config.volumes[0].path;
    assert_eq!(
        crate::filesystem::same_filesystem(&stage, volume).unwrap(),
        separate.is_none()
    );
    assert!(crate::filesystem::same_filesystem(volume, &config.catalog_path).unwrap());
    let proposal = granted(&config);
    let payload = proposal.review.payload_bytes;
    let plan = &proposal.plan_id;
    let sample = |phase| observe(&config, &stage, phase);
    let (empty, baseline) = sample("baseline");
    assert_eq!(empty.logical, 0);
    let mut session = RevisionStage::create(&stage.join(plan), &source(), &files()).unwrap();
    let (created, _) = sample("created");
    assert!(created.logical > 0);
    for (_, body, _) in bodies() {
        let server = Server::new(vec![ranged(body)]);
        session
            .stage_next_with(
                &crate::http::Http::fixture(&server.origin),
                &server.origin,
                body.len() as u64,
            )
            .unwrap();
        server.finish();
        sample("checkpoint");
    }
    assert!(session.is_staged().unwrap());
    let (full, untouched) = sample("staged");
    assert!(full.logical >= payload);
    assert_eq!(untouched.logical, baseline.logical);
    let publish = |stop| seal_staged_with(&config, plan, &session, kernel(), stop);
    assert_eq!(
        publish(Some(SealStop::BeforeRename)).unwrap_err().code,
        "seal_interrupted"
    );
    let (staged, copied) = sample("before_rename");
    assert_eq!(staged.logical, full.logical);
    assert!(copied.logical >= payload + baseline.logical);
    let prepared = prepare(&config, plan, kernel()).unwrap();
    assert!(prepared.reservation.is_file());
    assert_eq!(
        remaining_copy_bytes(&prepared.copy_root, &prepared.selected).unwrap(),
        0
    );
    assert_eq!(
        publish(Some(SealStop::BeforeCatalog)).unwrap_err().code,
        "seal_interrupted"
    );
    let (renamed, published) = sample("renamed");
    assert_eq!(renamed.logical, full.logical);
    assert_eq!(published.logical, copied.logical);
    assert_eq!(custody_count(&config), 0);
    let receipt = publish(None).unwrap();
    assert!(receipt.workspace_bytes.is_none());
    assert_eq!(custody_count(&config), 1);
    assert!(!prepared.reservation.exists());
    let (committed, recorded) = sample("committed");
    assert_eq!(committed.logical, full.logical);
    assert!(recorded.logical < published.logical);
    drop(session);
    // Resume the normal fetch path. A complete seal needs no publisher.
    let origin = "http://127.0.0.1:1";
    let recovered = fetch_with(
        &config,
        plan,
        &stage,
        &crate::http::Http::fixture(origin),
        origin,
        kernel(),
        None,
    )
    .unwrap();
    assert_eq!(receipt, recovered);
    let (clean, kept) = sample("cleaned");
    assert_eq!(clean.logical, 0);
    assert_eq!(clean.allocated, 0);
    assert_eq!(kept.logical, recorded.logical);
    assert_eq!(custody_count(&config), 1);
}
