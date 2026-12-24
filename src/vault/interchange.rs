//! Air-gapped interchange: RFC 8493 BagIt export and read-only vault diffs.
//! Never contacts a network, never modifies the vault, and never grants trust.
use super::{
    PreservedCopy, Status, adoption, check_path, db, open_catalog, report, scrub::verify_copy_dir,
    seal, watch::unix_now,
};
use crate::{Config, Error, Result, integrity::hex, verify};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const SNAPSHOT_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BagItExport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub output_dir: PathBuf,
    pub payload_files: usize,
    pub payload_bytes: u64,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DiffCopy {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub volume_label: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ProvenanceDiff {
    pub plan_id: String,
    pub left_provenance: String,
    pub right_provenance: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct VaultDiff {
    pub schema_version: u32,
    pub status: &'static str,
    pub only_in_left: Vec<DiffCopy>,
    pub only_in_right: Vec<DiffCopy>,
    pub in_both: usize,
    pub provenance_differences: Vec<ProvenanceDiff>,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

#[derive(Deserialize)]
struct StatusSnapshot {
    #[serde(default)]
    preserved: Vec<SnapshotCopy>,
}

#[derive(Deserialize)]
struct SnapshotCopy {
    plan_id: String,
    repo_id: String,
    resolved_revision: String,
    provenance: String,
    volume_label: String,
}

/// Export one verified sealed custody bundle as an RFC 8493 BagIt v1.0 directory.
/// Refuses existing output directories and overlapping vault/catalog paths.
pub fn export_bagit(config: &Config, plan_id: &str, output_dir: &Path) -> Result<BagItExport> {
    if !output_dir.is_absolute() {
        return Err(Error::new(
            "unsafe_path",
            "use an absolute path for --output",
        ));
    }
    check_path(output_dir)?;
    if output_dir.exists() {
        return Err(Error::new(
            "output_exists",
            "BagIt export destination already exists; choose a new directory",
        ));
    }
    for managed in
        std::iter::once(&config.catalog_path).chain(config.volumes.iter().map(|v| &v.path))
    {
        if crate::config::paths_overlap(output_dir, managed) {
            return Err(Error::new(
                "overlapping_vault_paths",
                "BagIt export destination must be outside the catalog and every vault volume",
            ));
        }
    }
    let catalog = open_catalog(config, false)?;
    let status: Status = report(&catalog, config)?;
    let (volume_label, repo_id, revision, relative_dir, provenance): (
        String,
        String,
        String,
        String,
        String,
    ) = catalog
        .db
        .query_row(
            "SELECT volume_label, repo_id, resolved_revision, relative_dir, provenance
             FROM custody WHERE plan_id = ?1",
            [plan_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(db)?
        .ok_or_else(|| Error::new("plan_not_found", "no custody record found for this plan"))?;

    let volume = status
        .volumes
        .iter()
        .find(|v| v.label == volume_label && v.state == "mounted")
        .ok_or_else(|| Error::new("volume_unavailable", "custody volume is not mounted"))?;
    let source_dir = volume.path.join(&relative_dir);
    verify_copy_dir(&source_dir, plan_id, &repo_id, &revision)?;
    let bundle_bytes = seal::read_capped(&source_dir.join(seal::BUNDLE_NAME), seal::BUNDLE_CAP)?;
    let bundle = seal::parse_published_bundle(&bundle_bytes)?;

    let data_dir = output_dir.join("data");
    fs::create_dir_all(&data_dir).map_err(super::io)?;
    let mut manifest_256 = Vec::new();
    let mut manifest_512 = Vec::new();
    let mut total_bytes = 0u64;
    let mut count = 0usize;

    let mut entries: Vec<(&str, PathBuf)> = bundle
        .files
        .iter()
        .map(|f| (f.path.as_str(), verify::local_path(&source_dir, &f.path)))
        .collect();
    entries.sort_by_key(|(rel, _)| *rel);

    for (rel, src) in &entries {
        let dst = verify::local_path(&data_dir, rel);
        let (size, sha256, sha512) = copy_and_hash(src, &dst)?;
        manifest_256.push(format!("{sha256}  data/{rel}"));
        manifest_512.push(format!("{sha512}  data/{rel}"));
        total_bytes = total_bytes.saturating_add(size);
        count += 1;
    }
    let dst_bundle = data_dir.join(seal::BUNDLE_NAME);
    let (bundle_size, bundle_256, bundle_512) = write_and_hash(&dst_bundle, &bundle_bytes)?;
    manifest_256.push(format!("{bundle_256}  data/{}", seal::BUNDLE_NAME));
    manifest_512.push(format!("{bundle_512}  data/{}", seal::BUNDLE_NAME));
    total_bytes = total_bytes.saturating_add(bundle_size);
    count += 1;
    manifest_256.sort();
    manifest_512.sort();

    let bagit_txt = b"BagIt-Version: 1.0\nTag-File-Character-Encoding: UTF-8\n";
    let today = super::upstream::utc(i64::try_from(unix_now()?).unwrap_or(0));
    let date = &today[..10];
    let bag_info = format!(
        "Bagging-Date: {date}\nPayload-Oxum: {total_bytes}.{count}\nExternal-Identifier: {plan_id}\nModelPrepper-Repo: {repo_id}\nModelPrepper-Revision: {revision}\nModelPrepper-Provenance: {provenance}\n"
    );
    let m256_bytes = format!("{}\n", manifest_256.join("\n"));
    let m512_bytes = format!("{}\n", manifest_512.join("\n"));

    let mut tag_256 = Vec::new();
    let mut tag_512 = Vec::new();
    for (name, bytes) in [
        ("bag-info.txt", bag_info.as_bytes()),
        ("bagit.txt", bagit_txt.as_slice()),
        ("manifest-sha256.txt", m256_bytes.as_bytes()),
        ("manifest-sha512.txt", m512_bytes.as_bytes()),
    ] {
        let (_, d256, d512) = write_and_hash(&output_dir.join(name), bytes)?;
        tag_256.push(format!("{d256}  {name}"));
        tag_512.push(format!("{d512}  {name}"));
    }
    tag_256.sort();
    tag_512.sort();
    write_and_hash(
        &output_dir.join("tagmanifest-sha256.txt"),
        format!("{}\n", tag_256.join("\n")).as_bytes(),
    )?;
    write_and_hash(
        &output_dir.join("tagmanifest-sha512.txt"),
        format!("{}\n", tag_512.join("\n")).as_bytes(),
    )?;
    adoption::sync_dir(output_dir)?;

    Ok(BagItExport {
        schema_version: 1,
        status: "exported",
        plan_id: plan_id.to_owned(),
        repo_id,
        resolved_revision: revision,
        output_dir: output_dir.to_path_buf(),
        payload_files: count,
        payload_bytes: total_bytes,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

/// Compare two saved `modelprepper status --json` snapshots offline.
pub fn vault_diff(left: &Path, right: &Path) -> Result<VaultDiff> {
    let left_map = read_snapshot(left)?;
    let right_map = read_snapshot(right)?;
    let mut only_in_left = Vec::new();
    let mut only_in_right = Vec::new();
    let mut provenance_differences = Vec::new();
    let mut in_both = 0usize;

    for (plan_id, lc) in &left_map {
        match right_map.get(plan_id) {
            None => only_in_left.push(DiffCopy {
                plan_id: lc.plan_id.clone(),
                repo_id: lc.repo_id.clone(),
                resolved_revision: lc.resolved_revision.clone(),
                provenance: lc.provenance.clone(),
                volume_label: lc.volume_label.clone(),
            }),
            Some(rc) => {
                in_both += 1;
                if lc.provenance != rc.provenance {
                    provenance_differences.push(ProvenanceDiff {
                        plan_id: plan_id.clone(),
                        left_provenance: lc.provenance.clone(),
                        right_provenance: rc.provenance.clone(),
                    });
                }
            }
        }
    }
    for (plan_id, rc) in &right_map {
        if !left_map.contains_key(plan_id) {
            only_in_right.push(DiffCopy {
                plan_id: rc.plan_id.clone(),
                repo_id: rc.repo_id.clone(),
                resolved_revision: rc.resolved_revision.clone(),
                provenance: rc.provenance.clone(),
                volume_label: rc.volume_label.clone(),
            });
        }
    }
    let identical =
        only_in_left.is_empty() && only_in_right.is_empty() && provenance_differences.is_empty();
    Ok(VaultDiff {
        schema_version: 1,
        status: if identical { "identical" } else { "differs" },
        only_in_left,
        only_in_right,
        in_both,
        provenance_differences,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

fn read_snapshot(path: &Path) -> Result<BTreeMap<String, PreservedCopy>> {
    check_path(path)?;
    let meta = fs::symlink_metadata(path).map_err(super::io)?;
    if super::is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > SNAPSHOT_LIMIT {
        return Err(Error::new(
            "invalid_snapshot",
            "status snapshot must be a regular file within 16 MiB",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(super::io)?
        .take(SNAPSHOT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(super::io)?;
    let snapshot: StatusSnapshot = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("invalid_snapshot", "status snapshot is not valid JSON"))?;
    let mut map = BTreeMap::new();
    for item in snapshot.preserved {
        map.insert(
            item.plan_id.clone(),
            PreservedCopy {
                plan_id: item.plan_id,
                repo_id: item.repo_id,
                resolved_revision: item.resolved_revision,
                provenance: item.provenance,
                volume_label: item.volume_label,
            },
        );
    }
    Ok(map)
}

fn copy_and_hash(src: &Path, dst: &Path) -> Result<(u64, String, String)> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(super::io)?;
    }
    let mut input = File::open(src).map_err(super::io)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(super::io)?;
    let mut h256 = Sha256::new();
    let mut h512 = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = input.read(&mut buf).map_err(super::io)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n]).map_err(super::io)?;
        h256.update(&buf[..n]);
        h512.update(&buf[..n]);
        size = size.saturating_add(n as u64);
    }
    output.sync_all().map_err(super::io)?;
    Ok((size, hex(&h256.finalize()), hex(&h512.finalize())))
}

fn write_and_hash(path: &Path, bytes: &[u8]) -> Result<(u64, String, String)> {
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(super::io)?;
    output.write_all(bytes).map_err(super::io)?;
    output.sync_all().map_err(super::io)?;
    Ok((
        bytes.len() as u64,
        hex(&Sha256::digest(bytes)),
        hex(&Sha512::digest(bytes)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bagit_export_writes_valid_rfc8493_manifests_and_diff_compares_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let primary = root.join("primary");
        let mut config = Config::default_for(root.join("catalog"), primary);
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("weights.bin"), b"hello-preservation").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/model",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        let out_dir = root.join("bag");
        let exported = export_bagit(&config, &imported.plan_id, &out_dir).unwrap();
        assert_eq!(exported.status, "exported");
        assert!(!exported.vault_mutated);
        assert!(out_dir.join("bagit.txt").is_file());
        assert!(out_dir.join("bag-info.txt").is_file());
        assert!(out_dir.join("data/weights.bin").is_file());
        assert!(out_dir.join("data/modelprepper-bundle.json").is_file());

        // Verify every line of manifest-sha256.txt and tagmanifest-sha256.txt matches disk.
        for manifest_name in ["manifest-sha256.txt", "tagmanifest-sha256.txt"] {
            let content = fs::read_to_string(out_dir.join(manifest_name)).unwrap();
            assert!(!content.trim().is_empty());
            for line in content.lines() {
                let (expected_hex, rel) = line.split_once("  ").unwrap();
                let actual = hex(&Sha256::digest(fs::read(out_dir.join(rel)).unwrap()));
                assert_eq!(actual, expected_hex, "{manifest_name}: {rel}");
            }
        }
        // Existing destination is refused.
        assert_eq!(
            export_bagit(&config, &imported.plan_id, &out_dir)
                .unwrap_err()
                .code,
            "output_exists"
        );

        // Diff two status snapshots.
        let left_path = root.join("left.json");
        let right_path = root.join("right.json");
        let status = crate::vault::status(&config).unwrap();
        let left_json = serde_json::to_vec(&status).unwrap();
        fs::write(&left_path, &left_json).unwrap();
        let mut right_val: serde_json::Value = serde_json::from_slice(&left_json).unwrap();
        right_val["preserved"][0]["provenance"] = serde_json::json!("other-provenance");
        right_val["preserved"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "plan_id": "b".repeat(64),
                "repo_id": "example/extra",
                "resolved_revision": "0123456789abcdef0123456789abcdef01234567",
                "provenance": "local-baseline",
                "volume_label": "primary"
            }));
        fs::write(&right_path, serde_json::to_vec(&right_val).unwrap()).unwrap();
        let diff = vault_diff(&left_path, &right_path).unwrap();
        assert_eq!(diff.status, "differs");
        assert_eq!(diff.in_both, 1);
        assert_eq!(diff.only_in_right.len(), 1);
        assert_eq!(diff.provenance_differences.len(), 1);
        let bag_text = crate::present::render_bagit_export(&exported, 80);
        assert!(bag_text.contains("exported") && bag_text.contains("example/model"));
        let diff_text = crate::present::render_vault_diff(&diff, 80);
        assert!(diff_text.contains("differs") && diff_text.contains("example/extra"));

        // Identical snapshot diff, relative path, overlap, and missing plan guards.
        let same = vault_diff(&left_path, &left_path).unwrap();
        assert_eq!(same.status, "identical");
        assert_eq!(same.in_both, 1);
        assert_eq!(
            export_bagit(&config, &imported.plan_id, Path::new("relative-bag"))
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert_eq!(
            export_bagit(&config, &imported.plan_id, &config.catalog_path.join("bag"))
                .unwrap_err()
                .code,
            "overlapping_vault_paths"
        );
        assert_eq!(
            export_bagit(&config, &"0".repeat(64), &root.join("missing-bag"))
                .unwrap_err()
                .code,
            "plan_not_found"
        );
        let bad_snap = root.join("bad.json");
        fs::write(&bad_snap, b"not json").unwrap();
        assert_eq!(
            vault_diff(&bad_snap, &left_path).unwrap_err().code,
            "invalid_snapshot"
        );
    }
}
