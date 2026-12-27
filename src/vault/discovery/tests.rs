use super::*;
use crate::{Inventory, hub::Resolution, vault};
use rusqlite::params;
use std::fs;
use tempfile::TempDir;

const REPO: &str = "example/model";

fn setup() -> (TempDir, Config) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = Config::default_for(root.join("catalog"), root.join("models"));
    vault::initialize(&config).unwrap();
    (dir, config)
}

fn save(config: &Config, selected: bool) -> vault::Proposal {
    let catalog = open_catalog(config, false).unwrap();
    let owner = identities(&catalog, config).unwrap();
    let mut inventory =
        Inventory::parse(include_str!("../../../tests/fixtures/inventory.json")).unwrap();
    let mut choice = FileChoice::default();
    if selected {
        inventory.layout = "gguf-v1".into();
        inventory.files[0].path = "small.gguf".into();
        choice.profile = Some("selected-gguf-v1".into());
        choice.select.push("small.gguf".into());
    }
    review::save_choosing(
        &catalog,
        config,
        Resolution {
            schema_version: 1,
            mode: "resolved_inventory",
            transfer_authorized: false,
            inventory,
            evidence: vec![],
            terms_not_captured: vec![],
            hub_repo_id: None,
            hub_created_at: None,
        },
        (
            owner.vault_id,
            owner.volumes[0].0.volume_id.clone(),
            50_000_000_000,
        ),
        &choice,
    )
    .unwrap()
}

fn original(catalog: &Catalog, id: &str, repo: &str, revision: &str, provenance: &str) {
    catalog.db.execute(
        "INSERT INTO custody(plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest)
         VALUES(?1, ?2, ?3, ?4, 'primary', 'private-path', 'unread manifest')",
        params![id, repo, revision, provenance],
    ).unwrap();
}

fn repos() -> BTreeSet<String> {
    BTreeSet::from([REPO.to_string()])
}

#[test]
fn same_plan_joins_once_and_selections_survive_without_a_mounted_volume() {
    let (dir, mut config) = setup();
    let first = save(&config, false);
    let other = save(&config, true);
    vault::decide(&config, &first.plan_id, Decision::Rejected).unwrap();
    let revision = &first.review.inventory.source.resolved_revision;
    let catalog = open_catalog(&config, false).unwrap();
    original(
        &catalog,
        &first.plan_id,
        REPO,
        revision,
        PROVENANCE_LOCAL_UPSTREAM,
    );
    original(
        &catalog,
        &"a".repeat(64),
        REPO,
        &"b".repeat(40),
        PROVENANCE_LOCAL_BASELINE,
    );
    original(
        &catalog,
        &"c".repeat(64),
        "local-tools/kit",
        revision,
        PROVENANCE_LOCAL_BASELINE,
    );
    original(
        &catalog,
        &"d".repeat(64),
        "non-hub",
        revision,
        PROVENANCE_UNRECORDED,
    );
    original(
        &catalog,
        &"e".repeat(64),
        "other/model",
        revision,
        PROVENANCE_RANGED_HTTPS,
    );
    catalog
        .db
        .execute(
            "INSERT INTO replicas VALUES(?1,'second','private-replica','unread replica')",
            [&other.plan_id],
        )
        .unwrap();
    drop(catalog);
    fs::rename(&config.volumes[0].path, dir.path().join("disconnected")).unwrap();
    let db = config.catalog_path.join("catalog.sqlite3");
    let before = fs::read(&db).unwrap();
    let found = lookup(
        &config,
        &BTreeSet::from([REPO.into(), "local-tools/kit".into()]),
    )
    .unwrap();
    assert_eq!(found.len(), 1);
    let rows = &found[REPO];
    assert_eq!(rows.len(), 3);
    assert!(
        rows.windows(2)
            .all(|pair| pair[0].plan_id < pair[1].plan_id)
    );
    let joined = rows
        .iter()
        .find(|row| row.plan_id == first.plan_id)
        .unwrap();
    assert_eq!(
        joined.provenance.as_deref(),
        Some(PROVENANCE_LOCAL_UPSTREAM)
    );
    let review = joined.review.as_ref().unwrap();
    assert_eq!(review.decision, Decision::Rejected);
    assert!(review.policy_current);
    assert_eq!(review.files_profile.as_ref(), Some(&config.files.profile));
    assert_eq!(
        review.selected_file_count,
        first.review.selected_files.len()
    );
    assert_eq!(review.payload_bytes, first.review.payload_bytes);
    assert_eq!(review.blocker_count, first.review.blockers.len());
    let copy = rows
        .iter()
        .find(|row| row.resolved_revision != *revision)
        .unwrap();
    assert!(copy.review.is_none());
    assert_eq!(copy.provenance.as_deref(), Some(PROVENANCE_LOCAL_BASELINE));
    let pending = rows
        .iter()
        .find(|row| row.plan_id == other.plan_id)
        .unwrap();
    assert!(pending.provenance.is_none());
    let review = pending.review.as_ref().unwrap();
    assert_eq!(review.decision, Decision::Pending);
    assert_eq!(review.selection, ["small.gguf"]);
    assert_eq!(review.files_profile.as_deref(), Some("selected-gguf-v1"));
    let json = serde_json::to_string(&found).unwrap();
    for hidden in [
        "private-path",
        "private-replica",
        "manifest",
        "evidence",
        "transfer_authorized",
    ] {
        assert!(!json.contains(hidden));
    }
    assert!(
        lookup(&config, &BTreeSet::from(["Example/model".into()]))
            .unwrap()
            .is_empty()
    );
    config.storage.min_free_bytes += 1;
    let stale = lookup(&config, &repos()).unwrap();
    for entry in stale[REPO]
        .iter()
        .filter_map(|record| record.review.as_ref())
    {
        assert!(!entry.policy_current);
        assert_eq!(entry.files_profile.is_some(), !entry.selection.is_empty());
    }
    assert_eq!(fs::read(db).unwrap(), before);
    assert!(!config.volumes[0].path.exists());
}

#[test]
fn empty_lookup_obeys_the_lock_and_never_upgrades_catalogs() {
    let (_dir, config) = setup();
    assert!(lookup(&config, &BTreeSet::new()).unwrap().is_empty());
    assert!(lookup(&config, &repos()).unwrap().is_empty());
    let catalog = open_catalog(&config, false).unwrap();
    assert_eq!(lookup(&config, &repos()).unwrap_err().code, "writer_busy");
    catalog.db.pragma_update(None, "user_version", 11).unwrap();
    drop(catalog);
    assert_eq!(
        lookup(&config, &repos()).unwrap_err().code,
        "catalog_upgrade_required"
    );
    let db = rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3")).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        11
    );
}

#[test]
fn inconsistent_custody_and_tampered_reviews_are_errors() {
    let (_dir, config) = setup();
    let p = save(&config, false);
    let catalog = open_catalog(&config, false).unwrap();
    original(&catalog, &p.plan_id, REPO, &"a".repeat(40), "unsupported");
    drop(catalog);
    assert_eq!(
        lookup(&config, &repos()).unwrap_err().code,
        "invalid_catalog"
    );
    let update = |sql: &str| {
        open_catalog(&config, false)
            .unwrap()
            .db
            .execute_batch(sql)
            .unwrap();
        lookup(&config, &repos()).unwrap_err().code
    };
    assert_eq!(
        update("UPDATE custody SET provenance='local-baseline'"),
        "invalid_catalog"
    );
    assert_eq!(
        update("UPDATE custody SET repo_id='other/model'"),
        "invalid_catalog"
    );
    assert_eq!(
        update("UPDATE custody SET volume_label='missing'"),
        "invalid_catalog"
    );
    assert_eq!(
        update(
            "DELETE FROM custody; UPDATE proposals SET observed_available_bytes='123456789012345678901'"
        ),
        "invalid_catalog"
    );
    assert_eq!(
        update("UPDATE proposals SET document='{}', observed_available_bytes='0'"),
        "invalid_proposal"
    );
}

#[test]
fn oversized_scans_and_results_fail_without_partial_matches() {
    let (_dir, config) = setup();
    let large = (0..=MAX_REPOS).map(|n| format!("example/{n}")).collect();
    assert_eq!(lookup(&config, &large).unwrap_err().code, "input_too_large");
    let catalog = open_catalog(&config, false).unwrap();
    catalog
        .db
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < ?1)
         INSERT INTO custody SELECT printf('%064x',i), ?2, printf('%040x',i),
          'local-baseline', 'primary', 'unused', 'unused' FROM n",
            params![MAX_PLANS as i64 + 1, REPO],
        )
        .unwrap();
    drop(catalog);
    assert_eq!(
        lookup(&config, &repos()).unwrap_err().code,
        "input_too_large"
    );
}
