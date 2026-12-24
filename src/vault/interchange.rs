//! Air-gapped interchange: RFC 8493 BagIt export and read-only vault diffs.
//! Never contacts a network, never modifies the vault, and never grants trust.
use super::{
    BaselineImport, PreservedCopy, Status, adoption, check_path, db, is_link_or_reparse,
    open_catalog, report, restore, scrub::verify_copy_dir, seal, watch::unix_now,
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
const TAG_FILE_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BagItVerification {
    pub schema_version: u32,
    pub ok: bool,
    pub status: &'static str,
    pub bag_dir: PathBuf,
    pub payload_files: usize,
    pub payload_bytes: u64,
    pub oxum_matched: bool,
    pub bundle_id: Option<String>,
    pub repo_id: Option<String>,
    pub resolved_revision: Option<String>,
    pub recorded_provenance: Option<String>,
    pub upstream_provenance_established: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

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

/// Verify an RFC 8493 BagIt v1.0 directory completely offline.
/// Never contacts the network, never mutates the vault, and never grants
/// upstream provenance or transfer authorization.
pub fn verify_bagit(bag_dir: &Path) -> Result<BagItVerification> {
    if !bag_dir.is_absolute() {
        return Err(Error::new("unsafe_path", "use an absolute path for --bag"));
    }
    check_path(bag_dir)?;
    let root_meta = fs::symlink_metadata(bag_dir)
        .map_err(|_| Error::new("bag_invalid", "BagIt directory does not exist"))?;
    if is_link_or_reparse(&root_meta) || !root_meta.is_dir() {
        return Err(Error::new(
            "unsafe_path",
            "BagIt root must be a regular directory, not a symlink",
        ));
    }

    let bagit_bytes = read_tag_file(&bag_dir.join("bagit.txt"))?;
    let bagit_text = std::str::from_utf8(&bagit_bytes)
        .map_err(|_| Error::new("bag_invalid", "bagit.txt is not valid UTF-8"))?;
    let bagit_fields = parse_tag_fields(bagit_text);
    if bagit_fields.get("BagIt-Version").map(String::as_str) != Some("1.0")
        || bagit_fields
            .get("Tag-File-Character-Encoding")
            .map(String::as_str)
            != Some("UTF-8")
    {
        return Err(Error::new(
            "bag_invalid",
            "bagit.txt must declare BagIt-Version 1.0 and UTF-8 encoding",
        ));
    }

    let bag_info_bytes = read_tag_file(&bag_dir.join("bag-info.txt"))?;
    let bag_info_text = std::str::from_utf8(&bag_info_bytes)
        .map_err(|_| Error::new("bag_invalid", "bag-info.txt is not valid UTF-8"))?;
    let bag_info = parse_tag_fields(bag_info_text);

    // Verify tag manifests against every required core tag file and any extra listed tag files.
    let tag256 = parse_manifest(&bag_dir.join("tagmanifest-sha256.txt"), 64, false)?;
    let tag512 = parse_manifest(&bag_dir.join("tagmanifest-sha512.txt"), 128, false)?;
    if tag256.len() != tag512.len() || !tag256.keys().eq(tag512.keys()) {
        return Err(Error::new(
            "bag_manifest_mismatch",
            "tagmanifest-sha256.txt and tagmanifest-sha512.txt list different files",
        ));
    }
    for required in [
        "bag-info.txt",
        "bagit.txt",
        "manifest-sha256.txt",
        "manifest-sha512.txt",
    ] {
        if !tag256.contains_key(required) {
            return Err(Error::new(
                "bag_manifest_mismatch",
                format!("tag manifest omits required file {required}"),
            ));
        }
    }
    for (rel, expected256) in &tag256 {
        let expected512 = &tag512[rel];
        let path = verify::local_path(bag_dir, rel);
        let (_, actual256, actual512) = hash_regular_file(&path)?;
        if actual256 != *expected256 || actual512 != *expected512 {
            return Err(Error::new(
                "bag_checksum_mismatch",
                format!("tag file {rel} failed checksum verification"),
            ));
        }
    }

    // Parse and cross-check payload manifests.
    let m256 = parse_manifest(&bag_dir.join("manifest-sha256.txt"), 64, true)?;
    let m512 = parse_manifest(&bag_dir.join("manifest-sha512.txt"), 128, true)?;
    if m256.len() != m512.len() || !m256.keys().eq(m512.keys()) {
        return Err(Error::new(
            "bag_manifest_mismatch",
            "manifest-sha256.txt and manifest-sha512.txt list different files",
        ));
    }

    let data_dir = bag_dir.join("data");
    check_path(&data_dir)?;
    let data_meta = fs::symlink_metadata(&data_dir)
        .map_err(|_| Error::new("bag_invalid", "BagIt data directory is missing"))?;
    if is_link_or_reparse(&data_meta) || !data_meta.is_dir() {
        return Err(Error::new(
            "unsafe_path",
            "BagIt data directory must be a regular directory",
        ));
    }
    let mut disk_files = Vec::new();
    collect_bag_files(&data_dir, &data_dir, &mut disk_files)?;
    disk_files.sort();
    for rel in &disk_files {
        if !m256.contains_key(rel) {
            return Err(Error::new(
                "unexpected_bag_file",
                format!("data directory contains unlisted file {rel}"),
            ));
        }
    }
    let mut payload_bytes = 0u64;
    let mut payload_files = 0usize;
    for (rel, expected256) in &m256 {
        let expected512 = &m512[rel];
        let inner = rel.strip_prefix("data/").ok_or_else(|| {
            Error::new("bag_invalid", "manifest payload path must start with data/")
        })?;
        let path = verify::local_path(&data_dir, inner);
        let (size, actual256, actual512) = match hash_regular_file(&path) {
            Ok(triple) => triple,
            Err(err) if err.code == "file_missing" => {
                return Err(Error::new(
                    "bag_missing_file",
                    format!("payload file {rel} is missing"),
                ));
            }
            Err(err) => return Err(err),
        };
        if actual256 != *expected256 || actual512 != *expected512 {
            return Err(Error::new(
                "bag_checksum_mismatch",
                format!("payload file {rel} failed checksum verification"),
            ));
        }
        payload_bytes = payload_bytes.saturating_add(size);
        payload_files += 1;
    }

    let expected_oxum = format!("{payload_bytes}.{payload_files}");
    let oxum_matched = match bag_info.get("Payload-Oxum") {
        Some(value) if value == &expected_oxum => true,
        Some(_) => {
            return Err(Error::new(
                "bag_oxum_mismatch",
                format!("Payload-Oxum does not match measured {expected_oxum}"),
            ));
        }
        None => false,
    };

    let bundle_path = data_dir.join(seal::BUNDLE_NAME);
    let (bundle_id, repo_id, resolved_revision, recorded_provenance) = if bundle_path.exists() {
        let bundle = seal::read_published_bundle(&bundle_path)?;
        (
            Some(bundle.bundle_id),
            Some(bundle.repo_id),
            Some(bundle.resolved_revision),
            (!bundle.provenance.is_empty()).then_some(bundle.provenance),
        )
    } else {
        (
            bag_info.get("External-Identifier").cloned(),
            bag_info.get("ModelPrepper-Repo").cloned(),
            bag_info.get("ModelPrepper-Revision").cloned(),
            bag_info.get("ModelPrepper-Provenance").cloned(),
        )
    };

    Ok(BagItVerification {
        schema_version: 1,
        ok: true,
        status: "verified",
        bag_dir: bag_dir.to_path_buf(),
        payload_files,
        payload_bytes,
        oxum_matched,
        bundle_id,
        repo_id,
        resolved_revision,
        recorded_provenance,
        upstream_provenance_established: false,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

/// Verify an RFC 8493 BagIt pack offline and import its payload as `local-baseline`.
/// Never assigns upstream provenance or authorizes network transfers.
pub fn import_bagit(
    config: &Config,
    bag_dir: &Path,
    volume: Option<&str>,
) -> Result<BaselineImport> {
    let verified = verify_bagit(bag_dir)?;
    let (Some(repo_id), Some(revision)) = (verified.repo_id, verified.resolved_revision) else {
        return Err(Error::new(
            "bag_missing_identity",
            "BagIt pack does not identify a repository and 40-character commit",
        ));
    };
    let target_volume = volume.unwrap_or(&config.storage.default_volume);
    restore::import_baseline(
        config,
        &bag_dir.join("data"),
        &repo_id,
        &revision,
        target_volume,
    )
}

fn read_tag_file(path: &Path) -> Result<Vec<u8>> {
    check_path(path)?;
    let meta = fs::symlink_metadata(path).map_err(|_| {
        Error::new(
            "bag_invalid",
            format!("missing BagIt tag file {}", path.display()),
        )
    })?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > TAG_FILE_LIMIT {
        return Err(Error::new(
            "bag_invalid",
            "BagIt tag file must be a regular file within 16 MiB",
        ));
    }
    let mut out = Vec::new();
    File::open(path)
        .map_err(super::io)?
        .take(TAG_FILE_LIMIT + 1)
        .read_to_end(&mut out)
        .map_err(super::io)?;
    if out.len() as u64 > TAG_FILE_LIMIT {
        return Err(Error::new(
            "bag_invalid",
            "BagIt tag file exceeds 16 MiB limit",
        ));
    }
    Ok(out)
}

fn parse_tag_fields(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        if let Some((key, val)) = line.split_once(':') {
            map.insert(key.trim().to_owned(), val.trim().to_owned());
        }
    }
    map
}

fn parse_manifest(
    path: &Path,
    hex_len: usize,
    require_data_prefix: bool,
) -> Result<BTreeMap<String, String>> {
    let bytes = read_tag_file(path)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Error::new("bag_invalid", "BagIt manifest is not valid UTF-8"))?;
    let mut entries = BTreeMap::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (digest, rel) = line
            .split_once("  ")
            .ok_or_else(|| Error::new("bag_invalid", "BagIt manifest line is malformed"))?;
        let digest = digest.to_ascii_lowercase();
        crate::validation::validate_hex(&digest, hex_len)?;
        if require_data_prefix {
            let inner = rel.strip_prefix("data/").ok_or_else(|| {
                Error::new("bag_invalid", "payload manifest path must start with data/")
            })?;
            crate::validation::validate_file_path(inner)?;
        } else {
            crate::validation::validate_file_path(rel)?;
        }
        if entries.insert(rel.to_owned(), digest).is_some() {
            return Err(Error::new(
                "bag_invalid",
                format!("duplicate entry {rel} in BagIt manifest"),
            ));
        }
    }
    if entries.is_empty() {
        return Err(Error::new("bag_invalid", "BagIt manifest is empty"));
    }
    Ok(entries)
}

fn collect_bag_files(data_root: &Path, current: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(current).map_err(super::io)? {
        let entry = entry.map_err(super::io)?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(super::io)?;
        if is_link_or_reparse(&meta) {
            return Err(Error::new(
                "unsafe_path",
                "BagIt data directory cannot contain symlinks or reparse points",
            ));
        }
        if meta.is_dir() {
            collect_bag_files(data_root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(data_root)
                .map_err(|_| Error::new("unsafe_path", "BagIt payload path escaped data root"))?;
            let parts: Vec<&str> = rel
                .components()
                .map(|c| {
                    c.as_os_str()
                        .to_str()
                        .ok_or_else(|| Error::new("unsafe_path", "BagIt paths must be UTF-8"))
                })
                .collect::<Result<_>>()?;
            let inner = parts.join("/");
            crate::validation::validate_file_path(&inner)?;
            out.push(format!("data/{inner}"));
        } else {
            return Err(Error::new(
                "unsafe_path",
                "BagIt data directory contains a non-regular file",
            ));
        }
    }
    Ok(())
}

fn hash_regular_file(path: &Path) -> Result<(u64, String, String)> {
    check_path(path)?;
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::new("file_missing", format!("missing file {}", path.display()))
        } else {
            super::io(e)
        }
    })?;
    if is_link_or_reparse(&meta) || !meta.is_file() {
        return Err(Error::new(
            "unsafe_path",
            "BagIt entry must be a regular file",
        ));
    }
    let mut file = File::open(path).map_err(super::io)?;
    let mut h256 = Sha256::new();
    let mut h512 = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(super::io)?;
        if n == 0 {
            break;
        }
        h256.update(&buf[..n]);
        h512.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hex(&h256.finalize()), hex(&h512.finalize())))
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

        // Verify exported BagIt pack and reject tampering / stray files.
        let verified = verify_bagit(&out_dir).unwrap();
        assert!(verified.ok);
        assert_eq!(verified.status, "verified");
        assert!(verified.oxum_matched);
        assert!(!verified.upstream_provenance_established);
        assert_eq!(verified.repo_id.as_deref(), Some("example/model"));
        let vtext = crate::present::render_bagit_verification(&verified, 80);
        assert!(vtext.contains("verified") && vtext.contains("example/model"));
        assert_eq!(
            verify_bagit(Path::new("relative-bag")).unwrap_err().code,
            "unsafe_path"
        );

        // Import into a second independent vault strictly as local-baseline.
        let dst_dir = tempfile::tempdir().unwrap();
        let dst_root = fs::canonicalize(dst_dir.path()).unwrap();
        let mut dst_cfg = Config::default_for(dst_root.join("catalog"), dst_root.join("primary"));
        dst_cfg.storage.min_free_bytes = 1024;
        crate::vault::initialize(&dst_cfg).unwrap();
        let reimported = import_bagit(&dst_cfg, &out_dir, None).unwrap();
        assert_eq!(
            reimported.provenance,
            crate::vault::PROVENANCE_LOCAL_BASELINE
        );
        assert!(
            crate::vault::verify_sealed(&dst_cfg, &reimported.plan_id)
                .unwrap()
                .matched
        );

        // Extra unlisted file in data/ fails verification.
        let stray = out_dir.join("data/stray.txt");
        fs::write(&stray, b"oops").unwrap();
        assert_eq!(
            verify_bagit(&out_dir).unwrap_err().code,
            "unexpected_bag_file"
        );
        fs::remove_file(&stray).unwrap();

        // Tampered payload byte fails verification.
        let payload = out_dir.join("data/weights.bin");
        let original_payload = fs::read(&payload).unwrap();
        fs::write(&payload, b"hello-preservatioX").unwrap();
        assert_eq!(
            verify_bagit(&out_dir).unwrap_err().code,
            "bag_checksum_mismatch"
        );
        fs::write(&payload, &original_payload).unwrap();

        // Tampered tag file fails tagmanifest verification.
        let bag_info = out_dir.join("bag-info.txt");
        let orig_info = fs::read(&bag_info).unwrap();
        fs::write(
            &bag_info,
            format!("{}\nExtra: bad\n", String::from_utf8_lossy(&orig_info)),
        )
        .unwrap();
        assert_eq!(
            verify_bagit(&out_dir).unwrap_err().code,
            "bag_checksum_mismatch"
        );
        fs::write(&bag_info, &orig_info).unwrap();
        assert!(verify_bagit(&out_dir).unwrap().ok);
    }

    #[test]
    fn verify_and_import_bagit_reject_malformed_manifests_oxum_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let bag = root.join("synthetic-bag");
        fs::create_dir_all(bag.join("data/sub")).unwrap();
        let payload = b"abc";
        fs::write(bag.join("data/sub/file.bin"), payload).unwrap();
        let p256 = hex(&Sha256::digest(payload));
        let p512 = hex(&Sha512::digest(payload));
        let write_tags = |bag_root: &Path, bagit: &str, info: &str, m256: &str, m512: &str| {
            let mut t256 = Vec::new();
            let mut t512 = Vec::new();
            for (name, bytes) in [
                ("bag-info.txt", info.as_bytes()),
                ("bagit.txt", bagit.as_bytes()),
                ("manifest-sha256.txt", m256.as_bytes()),
                ("manifest-sha512.txt", m512.as_bytes()),
            ] {
                fs::write(bag_root.join(name), bytes).unwrap();
                t256.push(format!("{}  {name}", hex(&Sha256::digest(bytes))));
                t512.push(format!("{}  {name}", hex(&Sha512::digest(bytes))));
            }
            fs::write(
                bag_root.join("tagmanifest-sha256.txt"),
                format!("{}\n", t256.join("\n")),
            )
            .unwrap();
            fs::write(
                bag_root.join("tagmanifest-sha512.txt"),
                format!("{}\n", t512.join("\n")),
            )
            .unwrap();
        };

        let good_bagit = "BagIt-Version: 1.0\nTag-File-Character-Encoding: UTF-8\n";
        let good_m256 = format!("{p256}  data/sub/file.bin\n");
        let good_m512 = format!("{p512}  data/sub/file.bin\n");

        assert_eq!(
            verify_bagit(&root.join("nope")).unwrap_err().code,
            "bag_invalid"
        );

        write_tags(
            &bag,
            "BagIt-Version: 0.97\nTag-File-Character-Encoding: UTF-8\n",
            "Payload-Oxum: 3.1\n",
            &good_m256,
            &good_m512,
        );
        assert_eq!(verify_bagit(&bag).unwrap_err().code, "bag_invalid");

        write_tags(
            &bag,
            good_bagit,
            "External-Identifier: x\n",
            &good_m256,
            &good_m512,
        );
        let no_oxum = verify_bagit(&bag).unwrap();
        assert!(no_oxum.ok && !no_oxum.oxum_matched);
        let dst_cfg = Config::default_for(root.join("c"), root.join("v"));
        assert_eq!(
            import_bagit(&dst_cfg, &bag, None).unwrap_err().code,
            "bag_missing_identity"
        );

        write_tags(
            &bag,
            good_bagit,
            "Payload-Oxum: 99.1\n",
            &good_m256,
            &good_m512,
        );
        assert_eq!(verify_bagit(&bag).unwrap_err().code, "bag_oxum_mismatch");

        write_tags(
            &bag,
            good_bagit,
            "Payload-Oxum: 3.1\n",
            &good_m256,
            &format!("{p512}  data/other.bin\n"),
        );
        assert_eq!(
            verify_bagit(&bag).unwrap_err().code,
            "bag_manifest_mismatch"
        );

        let bad_m = root.join("bad_m.txt");
        fs::write(&bad_m, "not-a-manifest-line\n").unwrap();
        assert_eq!(
            parse_manifest(&bad_m, 64, true).unwrap_err().code,
            "bag_invalid"
        );
        let dup_m = root.join("dup_m.txt");
        fs::write(&dup_m, format!("{p256}  data/a\n{p256}  data/a\n")).unwrap();
        assert_eq!(
            parse_manifest(&dup_m, 64, true).unwrap_err().code,
            "bag_invalid"
        );
        let empty_m = root.join("empty_m.txt");
        fs::write(&empty_m, "\n").unwrap();
        assert_eq!(
            parse_manifest(&empty_m, 64, true).unwrap_err().code,
            "bag_invalid"
        );
        let noprefix_m = root.join("noprefix_m.txt");
        fs::write(&noprefix_m, format!("{p256}  file.bin\n")).unwrap();
        assert_eq!(
            parse_manifest(&noprefix_m, 64, true).unwrap_err().code,
            "bag_invalid"
        );

        write_tags(
            &bag,
            good_bagit,
            "Payload-Oxum: 3.1\n",
            &good_m256,
            &good_m512,
        );
        fs::write(
            bag.join("tagmanifest-sha256.txt"),
            format!("{}  bagit.txt\n", hex(&Sha256::digest(good_bagit))),
        )
        .unwrap();
        fs::write(
            bag.join("tagmanifest-sha512.txt"),
            format!("{}  bagit.txt\n", hex(&Sha512::digest(good_bagit))),
        )
        .unwrap();
        assert_eq!(
            verify_bagit(&bag).unwrap_err().code,
            "bag_manifest_mismatch"
        );

        fs::write(
            bag.join("tagmanifest-sha512.txt"),
            format!("{}  bag-info.txt\n", hex(&Sha512::digest("x"))),
        )
        .unwrap();
        assert_eq!(
            verify_bagit(&bag).unwrap_err().code,
            "bag_manifest_mismatch"
        );

        write_tags(
            &bag,
            good_bagit,
            "Payload-Oxum: 3.1\n",
            &good_m256,
            &good_m512,
        );
        fs::remove_file(bag.join("data/sub/file.bin")).unwrap();
        assert_eq!(verify_bagit(&bag).unwrap_err().code, "bag_missing_file");

        fs::remove_dir_all(bag.join("data")).unwrap();
        assert_eq!(verify_bagit(&bag).unwrap_err().code, "bag_invalid");

        fs::write(bag.join("bagit.txt"), [0xFFu8, 0xFE]).unwrap();
        assert_eq!(verify_bagit(&bag).unwrap_err().code, "bag_invalid");

        // Symlink inside data/ is rejected without following.
        #[cfg(unix)]
        {
            let sym_bag = root.join("sym-bag");
            fs::create_dir_all(sym_bag.join("data")).unwrap();
            let target = root.join("outside.bin");
            fs::write(&target, b"outside").unwrap();
            std::os::unix::fs::symlink(&target, sym_bag.join("data/link.bin")).unwrap();
            let m256 = format!("{}  data/link.bin\n", hex(&Sha256::digest(b"outside")));
            let m512 = format!("{}  data/link.bin\n", hex(&Sha512::digest(b"outside")));
            write_tags(&sym_bag, good_bagit, "Payload-Oxum: 7.1\n", &m256, &m512);
            assert_eq!(verify_bagit(&sym_bag).unwrap_err().code, "unsafe_path");

            // Symlink as bag root is rejected.
            let root_link = root.join("root-link");
            std::os::unix::fs::symlink(&sym_bag, &root_link).unwrap();
            assert_eq!(
                verify_bagit(&root_link).unwrap_err().code,
                "unsafe_vault_path"
            );
        }
        // Non-UTF-8 bag-info.txt and manifest fail closed.
        let bad_info_bag = root.join("bad-info-bag");
        fs::create_dir_all(bad_info_bag.join("data")).unwrap();
        fs::write(bad_info_bag.join("data/f"), b"x").unwrap();
        write_tags(
            &bad_info_bag,
            good_bagit,
            "Payload-Oxum: 1.1\n",
            &format!("{}  data/f\n", hex(&Sha256::digest(b"x"))),
            &format!("{}  data/f\n", hex(&Sha512::digest(b"x"))),
        );
        fs::write(bad_info_bag.join("bag-info.txt"), [0xFFu8, 0xFE]).unwrap();
        assert_eq!(verify_bagit(&bad_info_bag).unwrap_err().code, "bag_invalid");
        // Tag manifest entry pointing to missing file fails with file_missing.
        write_tags(
            &bad_info_bag,
            good_bagit,
            "Payload-Oxum: 1.1\n",
            &format!("{}  data/f\n", hex(&Sha256::digest(b"x"))),
            &format!("{}  data/f\n", hex(&Sha512::digest(b"x"))),
        );
        let extra = format!("{}  missing-tag.txt\n", hex(&Sha256::digest(b"x")));
        let mut t256 = fs::read_to_string(bad_info_bag.join("tagmanifest-sha256.txt")).unwrap();
        t256.push_str(&extra);
        let mut t512 = fs::read_to_string(bad_info_bag.join("tagmanifest-sha512.txt")).unwrap();
        t512.push_str(&format!(
            "{}  missing-tag.txt\n",
            hex(&Sha512::digest(b"x"))
        ));
        fs::write(bad_info_bag.join("tagmanifest-sha256.txt"), t256).unwrap();
        fs::write(bad_info_bag.join("tagmanifest-sha512.txt"), t512).unwrap();
        assert_eq!(
            verify_bagit(&bad_info_bag).unwrap_err().code,
            "file_missing"
        );

        // Missing bagit.txt and non-UTF-8 manifest fail cleanly.
        fs::remove_file(bad_info_bag.join("bagit.txt")).unwrap();
        assert_eq!(verify_bagit(&bad_info_bag).unwrap_err().code, "bag_invalid");
        let bin_manifest = root.join("bin_manifest.txt");
        fs::write(&bin_manifest, [0xFFu8, 0xFE]).unwrap();
        assert_eq!(
            parse_manifest(&bin_manifest, 64, true).unwrap_err().code,
            "bag_invalid"
        );
        // Non-directory root fails closed.
        let file_bag = root.join("not-a-dir");
        fs::write(&file_bag, b"x").unwrap();
        assert_eq!(verify_bagit(&file_bag).unwrap_err().code, "unsafe_path");
        // Tag manifest path validation rejects traversal.
        let trav_m = root.join("trav_m.txt");
        fs::write(
            &trav_m,
            format!("{}  ../escape.txt\n", hex(&Sha256::digest(b"x"))),
        )
        .unwrap();
        assert_eq!(
            parse_manifest(&trav_m, 64, false).unwrap_err().code,
            "unsafe_path"
        );
    }
}
