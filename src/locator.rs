//! Offline recovery locator qualification against independently retained ModelPrepper reviews.
//!
//! Compares a user-supplied, bounded local recovery manifest (such as an OpenFace catalog
//! entry) against a saved publisher review without contacting any network host, initiating
//! peer transfers, or creating transfer grants. Explicitly distinguishes raw file SHA-256,
//! Git blob SHA-1, torrent piece roots, and archive infohashes.

use crate::inventory::HashAlgorithm;
use crate::validation::{normalize_repo, unique_paths, validate_hex};
use crate::vault::SourceReview;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

impl LocatorQualificationReport {
    pub fn scope_note(&self) -> &'static str {
        match self.coverage {
            "complete_digest_match" => {
                "All selected file declarations match. Recovery link and signature not verified."
            }
            "unverified_no_review" => {
                "No saved review was compared. Recovery link and signature not verified."
            }
            _ => {
                "A complete declaration match could not be established. Recovery link and signature not verified."
            }
        }
    }

    pub fn signature_label(&self) -> &'static str {
        if self.witness_signature_present {
            "Present (third-party only, supplied and not authenticated)"
        } else {
            "Absent"
        }
    }
}

pub fn qualify_file(
    manifest: &std::path::Path,
    config_path: &std::path::Path,
    plan: Option<&str>,
) -> Result<LocatorQualificationReport> {
    let bytes = read_manifest_file(manifest)?;
    let Some(plan) = plan else {
        return qualify_against_review(&bytes, None);
    };
    validate_hex(plan, 64)?;
    let mut config = crate::Config::parse(&crate::cli::read_text(config_path)?)?;
    config.inspect_only = true;
    let located = crate::vault::locate(&config, config_path)?;
    let proposal = crate::vault::show_proposal(&located, plan)?;
    qualify_against_review(&bytes, Some(&proposal.review))
}

/// Maximum accepted recovery manifest file size (2 MiB).
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

/// Maximum number of file entries permitted in one recovery manifest.
pub const MAX_MANIFEST_FILES: usize = 10_000;

/// Maximum number of locator entries permitted in one recovery locator index.
pub const MAX_INDEX_ENTRIES: usize = 100;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLocatorIndex {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at_utc: Option<String>,
    pub locators: Vec<RecoveryLocatorManifest>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SharedOriginGroup {
    pub origin: String,
    pub count: usize,
    pub locator_uris: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct LocatorIndexReport {
    pub schema_version: u32,
    pub index_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated_at_utc: Option<String>,
    pub nominal_locator_count: usize,
    pub complete_match_count: usize,
    pub independent_origin_count: usize,
    pub false_redundancy: bool,
    pub shared_origins: Vec<SharedOriginGroup>,
    pub entries: Vec<LocatorQualificationReport>,
    pub guidance: String,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

fn origin_key(manifest: &RecoveryLocatorManifest) -> String {
    if let Some(origin) = &manifest.upstream_origin {
        return origin.trim().to_ascii_lowercase();
    }
    if let Ok(parsed) = url::Url::parse(manifest.locator_uri.trim())
        && let Some(host) = parsed.host_str()
    {
        return format!(
            "{}://{}",
            parsed.scheme().to_ascii_lowercase(),
            host.to_ascii_lowercase()
        );
    }
    manifest.locator_uri.trim().to_ascii_lowercase()
}

/// Qualify a bounded multi-locator recovery index file offline, detecting false redundancy
/// when two or more complete matches share the same upstream origin.
pub fn qualify_index_file(
    index_path: &std::path::Path,
    config_path: &std::path::Path,
    plan: Option<&str>,
) -> Result<LocatorIndexReport> {
    let bytes = read_manifest_file(index_path)?;
    let Some(plan) = plan else {
        return qualify_index_against_review(&bytes, None);
    };
    validate_hex(plan, 64)?;
    let mut config = crate::Config::parse(&crate::cli::read_text(config_path)?)?;
    config.inspect_only = true;
    let located = crate::vault::locate(&config, config_path)?;
    let proposal = crate::vault::show_proposal(&located, plan)?;
    qualify_index_against_review(&bytes, Some(&proposal.review))
}

/// Parse and evaluate a recovery locator index against an optional retained source review.
pub fn qualify_index_against_review(
    index_bytes: &[u8],
    review: Option<&SourceReview>,
) -> Result<LocatorIndexReport> {
    if index_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(Error::new(
            "manifest_too_large",
            format!("recovery index exceeds {MAX_MANIFEST_BYTES} byte limit"),
        ));
    }
    let text = std::str::from_utf8(index_bytes)
        .map_err(|_| Error::new("invalid_manifest", "recovery index must be valid UTF-8"))?;
    let mut index: RecoveryLocatorIndex = serde_json::from_str(text).map_err(|error| {
        Error::new(
            "invalid_manifest",
            format!("cannot parse recovery index: {error}"),
        )
    })?;
    if index.schema_version != 1 {
        return Err(Error::new(
            "unsupported_manifest_schema",
            format!(
                "recovery index schema_version {} is unsupported; expected 1",
                index.schema_version
            ),
        ));
    }
    if let Some(ts) = &index.generated_at_utc
        && (ts.trim().is_empty() || ts.len() > 64 || contains_control_or_bidi(ts))
    {
        return Err(Error::new(
            "invalid_manifest",
            "generated_at_utc must be 1 to 64 printable characters without control or bidi codes",
        ));
    }
    if index.locators.is_empty() || index.locators.len() > MAX_INDEX_ENTRIES {
        return Err(Error::new(
            "invalid_manifest",
            format!("locators must contain between 1 and {MAX_INDEX_ENTRIES} entries"),
        ));
    }
    let index_sha256 = crate::integrity::hex(&Sha256::digest(index_bytes));
    let mut entries = Vec::with_capacity(index.locators.len());
    let mut complete_origins: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for manifest in &mut index.locators {
        manifest.validate()?;
        let raw = serde_json::to_vec(manifest)
            .map_err(|e| Error::new("invalid_manifest", e.to_string()))?;
        let key = origin_key(manifest);
        let report = qualify_against_review(&raw, review)?;
        if report.coverage == "complete_digest_match" {
            complete_origins
                .entry(key)
                .or_default()
                .push(report.locator_uri.clone());
        }
        entries.push(report);
    }
    let complete_match_count = entries
        .iter()
        .filter(|e| e.coverage == "complete_digest_match")
        .count();
    let independent_origin_count = complete_origins.len();
    let shared_origins: Vec<SharedOriginGroup> = complete_origins
        .into_iter()
        .filter(|(_, uris)| uris.len() > 1)
        .map(|(origin, locator_uris)| SharedOriginGroup {
            count: locator_uris.len(),
            origin,
            locator_uris,
        })
        .collect();
    let false_redundancy = !shared_origins.is_empty();
    let guidance = if false_redundancy {
        "Multiple complete locators share an upstream origin; disabling that origin removes every grouped route.".into()
    } else if complete_match_count == 0 {
        "No complete digest-matched recovery locator was found; keep the verified local copy protected.".into()
    } else {
        "Verify any donor folder offline with `verify-local --config --plan` before adopting; listed locators do not prove availability.".into()
    };
    Ok(LocatorIndexReport {
        schema_version: 1,
        index_sha256,
        generated_at_utc: index.generated_at_utc,
        nominal_locator_count: entries.len(),
        complete_match_count,
        independent_origin_count,
        false_redundancy,
        shared_origins,
        entries,
        guidance,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

/// Digest identity types that appear in external recovery manifests.
///
/// Raw SHA-256, Git blob SHA-1, torrent piece roots, and archive infohashes are distinct
/// mathematical identities and are never conflated.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LocatorDigestKind {
    Sha256,
    GitBlobSha1,
    TorrentPieceRoot,
    ArchiveInfohash,
}

impl LocatorDigestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::GitBlobSha1 => "git_blob_sha1",
            Self::TorrentPieceRoot => "torrent_piece_root",
            Self::ArchiveInfohash => "archive_infohash",
        }
    }

    fn validate_digest(self, value: &str) -> Result<()> {
        match self {
            Self::Sha256 | Self::TorrentPieceRoot => validate_hex(value, 64),
            Self::GitBlobSha1 => validate_hex(value, 40),
            Self::ArchiveInfohash => {
                if value.len() != 40 && value.len() != 64 {
                    return Err(Error::new(
                        "invalid_manifest",
                        "archive_infohash must be 40 or 64 lowercase hex characters",
                    ));
                }
                validate_hex(value, value.len())
            }
        }
    }
}

/// Read raw bytes from a local recovery manifest file with a strict 2 MiB size cap,
/// preserving exact on-disk bytes for `manifest_sha256`.
pub fn read_manifest_file(path: &std::path::Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path).map_err(|error| {
        Error::new(
            "manifest_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    if crate::vault::is_link_or_reparse(&meta) {
        return Err(Error::new(
            "symlink_rejected",
            "recovery manifest cannot be a symlink or reparse point",
        ));
    }
    if !meta.is_file() {
        return Err(Error::new(
            "manifest_unreadable",
            format!("{} is not a regular file", path.display()),
        ));
    }
    let file = std::fs::File::open(path).map_err(|error| {
        Error::new(
            "manifest_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            Error::new(
                "manifest_unreadable",
                format!("cannot read {}: {error}", path.display()),
            )
        })?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(Error::new(
            "manifest_too_large",
            format!("recovery manifest exceeds {MAX_MANIFEST_BYTES} byte limit"),
        ));
    }
    Ok(bytes)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocatorFile {
    pub path: String,
    pub size_bytes: u64,
    pub digest_kind: LocatorDigestKind,
    pub digest_value: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLocatorManifest {
    pub schema_version: u32,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_release: Option<String>,
    pub locator_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infohash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness_signature: Option<String>,
    pub repo_id: String,
    pub revision: String,
    pub representation: String,
    pub files: Vec<LocatorFile>,
}

impl RecoveryLocatorManifest {
    /// Parse and strictly validate a bounded JSON recovery locator manifest.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::new(
                "manifest_too_large",
                format!("recovery manifest exceeds {MAX_MANIFEST_BYTES} byte limit"),
            ));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| Error::new("invalid_manifest", "recovery manifest must be valid UTF-8"))?;
        let mut manifest: Self = serde_json::from_str(text).map_err(|error| {
            Error::new(
                "invalid_manifest",
                format!("cannot parse recovery manifest: {error}"),
            )
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&mut self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(Error::new(
                "unsupported_manifest_schema",
                format!(
                    "recovery manifest schema_version {} is unsupported; expected 1",
                    self.schema_version
                ),
            ));
        }
        if self.source_id.trim().is_empty()
            || self.source_id.len() > 64
            || contains_control_or_bidi(&self.source_id)
        {
            return Err(Error::new(
                "invalid_manifest",
                "source_id must be 1 to 64 printable characters without control or bidi codes",
            ));
        }
        if let Some(release) = &self.source_release
            && (release.trim().is_empty()
                || release.len() > 64
                || contains_control_or_bidi(release))
        {
            return Err(Error::new(
                "invalid_manifest",
                "source_release must be 1 to 64 printable characters without control or bidi codes",
            ));
        }
        if self.locator_uri.trim().is_empty()
            || self.locator_uri.len() > 2048
            || contains_control_or_bidi(&self.locator_uri)
        {
            return Err(Error::new(
                "invalid_manifest",
                "locator_uri must be 1 to 2048 printable characters without control or bidi codes",
            ));
        }
        if let Some(origin) = &self.upstream_origin
            && (origin.trim().is_empty() || origin.len() > 512 || contains_control_or_bidi(origin))
        {
            return Err(Error::new(
                "invalid_manifest",
                "upstream_origin must be 1 to 512 printable characters without control or bidi codes",
            ));
        }
        self.repo_id = normalize_repo(&self.repo_id)?;
        validate_hex(&self.revision, 40)?;
        if self.representation != "original" && self.representation != "derivative" {
            return Err(Error::new(
                "invalid_manifest",
                "representation must be `original` or `derivative`",
            ));
        }
        if let Some(infohash) = &self.infohash {
            if infohash.len() != 40 && infohash.len() != 64 {
                return Err(Error::new(
                    "invalid_manifest",
                    "infohash must be 40 or 64 lowercase hex characters",
                ));
            }
            validate_hex(infohash, infohash.len())?;
        }
        if self.files.is_empty() || self.files.len() > MAX_MANIFEST_FILES {
            return Err(Error::new(
                "invalid_manifest",
                format!("files must contain between 1 and {MAX_MANIFEST_FILES} entries"),
            ));
        }
        unique_paths(self.files.iter().map(|entry| entry.path.as_str()))?;
        for entry in &self.files {
            entry.digest_kind.validate_digest(&entry.digest_value)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct LocatorFileComparison {
    pub path: String,
    pub status: &'static str,
    pub expected_size_bytes: Option<u64>,
    pub locator_size_bytes: Option<u64>,
    pub expected_digest_kind: Option<&'static str>,
    pub locator_digest_kind: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct LocatorQualificationReport {
    pub schema_version: u32,
    pub coverage: &'static str,
    pub source_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_release: Option<String>,
    pub manifest_sha256: String,
    pub locator_uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub infohash: Option<String>,
    pub witness_signature_present: bool,
    pub manifest_repo_id: String,
    pub manifest_revision: String,
    pub manifest_representation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_repo_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_representation: Option<&'static str>,
    pub matched_files: usize,
    pub uncomparable_files: usize,
    pub missing_files: usize,
    pub conflicting_files: usize,
    pub extra_locator_files: Vec<String>,
    pub blockers: Vec<&'static str>,
    pub files: Vec<LocatorFileComparison>,
    pub network_contact: bool,
    pub transfer_authorized: bool,
    pub publisher_provenance_established: bool,
    pub redistribution_rights_checked: bool,
    pub offline_runtime_ready: bool,
}

fn contains_control_or_bidi(text: &str) -> bool {
    text.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
    })
}

fn review_representation(review: &SourceReview) -> &'static str {
    if review.files_profile.as_deref() == Some("selected-gguf-v1")
        || review.inventory.layout == "gguf-v1"
    {
        "derivative"
    } else {
        "original"
    }
}

fn hash_algorithm_label(alg: HashAlgorithm) -> &'static str {
    match alg {
        HashAlgorithm::Sha256 => "sha256",
        HashAlgorithm::GitSha1 => "git_blob_sha1",
    }
}

/// Qualify a bounded local recovery manifest offline against an optional retained ModelPrepper
/// source review. Never contacts the network, never creates a grant, and never treats a
/// third-party witness signature or infohash as publisher provenance.
pub fn qualify_against_review(
    manifest_bytes: &[u8],
    review: Option<&SourceReview>,
) -> Result<LocatorQualificationReport> {
    let manifest = RecoveryLocatorManifest::parse_bytes(manifest_bytes)?;
    let manifest_sha256 = crate::integrity::hex(&Sha256::digest(manifest_bytes));
    let witness_signature_present = manifest
        .witness_signature
        .as_deref()
        .is_some_and(|sig| !sig.trim().is_empty());

    let Some(review) = review else {
        let files = manifest
            .files
            .iter()
            .map(|entry| LocatorFileComparison {
                path: entry.path.clone(),
                status: "unverified_no_review",
                expected_size_bytes: None,
                locator_size_bytes: Some(entry.size_bytes),
                expected_digest_kind: None,
                locator_digest_kind: Some(entry.digest_kind.as_str()),
            })
            .collect();
        return Ok(LocatorQualificationReport {
            schema_version: 1,
            coverage: "unverified_no_review",
            source_id: manifest.source_id,
            source_release: manifest.source_release,
            manifest_sha256,
            locator_uri: manifest.locator_uri,
            upstream_origin: manifest.upstream_origin,
            infohash: manifest.infohash,
            witness_signature_present,
            manifest_repo_id: manifest.repo_id,
            manifest_revision: manifest.revision,
            manifest_representation: manifest.representation,
            review_repo_id: None,
            review_revision: None,
            review_representation: None,
            matched_files: 0,
            uncomparable_files: manifest.files.len(),
            missing_files: 0,
            conflicting_files: 0,
            extra_locator_files: Vec::new(),
            blockers: vec!["no_retained_publisher_review"],
            files,
            network_contact: false,
            transfer_authorized: false,
            publisher_provenance_established: false,
            redistribution_rights_checked: false,
            offline_runtime_ready: false,
        });
    };

    let expected_repo = normalize_repo(&review.inventory.source.repo_id)?;
    let expected_revision = review.inventory.source.resolved_revision.clone();
    let expected_rep = review_representation(review);

    let mut blockers: BTreeSet<&'static str> = BTreeSet::new();
    let mut has_conflict = false;
    if manifest.repo_id != expected_repo {
        blockers.insert("repo_mismatch");
        has_conflict = true;
    }
    if manifest.revision != expected_revision {
        blockers.insert("stale_or_different_commit");
        has_conflict = true;
    }
    if manifest.representation != expected_rep {
        blockers.insert("representation_mismatch");
        has_conflict = true;
    }
    if review.selected_files.is_empty() {
        blockers.insert("empty_review_selection");
        has_conflict = true;
    }

    let locator_map: BTreeMap<&str, &LocatorFile> = manifest
        .files
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    let mut seen_paths: BTreeSet<&str> = BTreeSet::new();

    let mut files = Vec::with_capacity(review.selected_files.len());
    let mut matched_files = 0usize;
    let mut uncomparable_files = 0usize;
    let mut missing_files = 0usize;
    let mut conflicting_files = 0usize;

    for expected in &review.selected_files {
        seen_paths.insert(expected.path.as_str());
        let expected_kind = expected
            .upstream_hash
            .as_ref()
            .map(|h| hash_algorithm_label(h.algorithm));
        let Some(found) = locator_map.get(expected.path.as_str()) else {
            missing_files += 1;
            blockers.insert("missing_selected_file");
            files.push(LocatorFileComparison {
                path: expected.path.clone(),
                status: "missing_in_locator",
                expected_size_bytes: Some(expected.size_bytes),
                locator_size_bytes: None,
                expected_digest_kind: expected_kind,
                locator_digest_kind: None,
            });
            continue;
        };

        if found.size_bytes != expected.size_bytes {
            conflicting_files += 1;
            has_conflict = true;
            blockers.insert("file_size_mismatch");
            files.push(LocatorFileComparison {
                path: expected.path.clone(),
                status: "size_mismatch",
                expected_size_bytes: Some(expected.size_bytes),
                locator_size_bytes: Some(found.size_bytes),
                expected_digest_kind: expected_kind,
                locator_digest_kind: Some(found.digest_kind.as_str()),
            });
            continue;
        }

        let status = match (&expected.upstream_hash, found.digest_kind) {
            (Some(upstream), LocatorDigestKind::Sha256)
                if upstream.algorithm == HashAlgorithm::Sha256 =>
            {
                if upstream.value == found.digest_value {
                    matched_files += 1;
                    "digest_matched"
                } else {
                    conflicting_files += 1;
                    has_conflict = true;
                    blockers.insert("digest_conflict");
                    "digest_conflict"
                }
            }
            (Some(upstream), LocatorDigestKind::GitBlobSha1)
                if upstream.algorithm == HashAlgorithm::GitSha1 =>
            {
                if upstream.value == found.digest_value {
                    matched_files += 1;
                    "digest_matched"
                } else {
                    conflicting_files += 1;
                    has_conflict = true;
                    blockers.insert("digest_conflict");
                    "digest_conflict"
                }
            }
            _ => {
                uncomparable_files += 1;
                blockers.insert("uncomparable_digest_kind");
                "uncomparable_digest_kind"
            }
        };

        files.push(LocatorFileComparison {
            path: expected.path.clone(),
            status,
            expected_size_bytes: Some(expected.size_bytes),
            locator_size_bytes: Some(found.size_bytes),
            expected_digest_kind: expected_kind,
            locator_digest_kind: Some(found.digest_kind.as_str()),
        });
    }

    let extra_locator_files: Vec<String> = manifest
        .files
        .iter()
        .filter(|entry| !seen_paths.contains(entry.path.as_str()))
        .map(|entry| entry.path.clone())
        .collect();

    let coverage = if has_conflict || conflicting_files > 0 {
        "conflicting"
    } else if missing_files > 0 {
        "partial"
    } else if uncomparable_files > 0 {
        "unverified_digest_kind"
    } else {
        "complete_digest_match"
    };

    Ok(LocatorQualificationReport {
        schema_version: 1,
        coverage,
        source_id: manifest.source_id,
        source_release: manifest.source_release,
        manifest_sha256,
        locator_uri: manifest.locator_uri,
        upstream_origin: manifest.upstream_origin,
        infohash: manifest.infohash,
        witness_signature_present,
        manifest_repo_id: manifest.repo_id,
        manifest_revision: manifest.revision,
        manifest_representation: manifest.representation,
        review_repo_id: Some(expected_repo),
        review_revision: Some(expected_revision),
        review_representation: Some(expected_rep),
        matched_files,
        uncomparable_files,
        missing_files,
        conflicting_files,
        extra_locator_files,
        blockers: blockers.into_iter().collect(),
        files,
        network_contact: false,
        transfer_authorized: false,
        publisher_provenance_established: false,
        redistribution_rights_checked: false,
        offline_runtime_ready: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{
        EvidenceStatus, Inventory, LicenseEvidence, Role, Source, SourceFile, UpstreamHash,
    };
    use serde_json::json;

    const COMMIT_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const COMMIT_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const WEIGHT_SHA256: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const OTHER_SHA256: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const CONFIG_SHA1: &str = "3333333333333333333333333333333333333333";
    const LICENSE_SHA1: &str = "4444444444444444444444444444444444444444";
    const TOKENIZER_SHA1: &str = "5555555555555555555555555555555555555555";
    const PIECE_ROOT: &str = "6666666666666666666666666666666666666666666666666666666666666666";
    const INFOHASH: &str = "7777777777777777777777777777777777777777";

    fn sample_review(profile: Option<&str>, layout: &str) -> SourceReview {
        let files = vec![
            SourceFile {
                path: "model.safetensors".into(),
                size_bytes: 1024,
                upstream_hash: Some(UpstreamHash {
                    algorithm: HashAlgorithm::Sha256,
                    value: WEIGHT_SHA256.into(),
                }),
                role: Role::Weight,
                required: true,
            },
            SourceFile {
                path: "config.json".into(),
                size_bytes: 64,
                upstream_hash: Some(UpstreamHash {
                    algorithm: HashAlgorithm::GitSha1,
                    value: CONFIG_SHA1.into(),
                }),
                role: Role::Config,
                required: true,
            },
            SourceFile {
                path: "tokenizer.json".into(),
                size_bytes: 128,
                upstream_hash: Some(UpstreamHash {
                    algorithm: HashAlgorithm::GitSha1,
                    value: TOKENIZER_SHA1.into(),
                }),
                role: Role::Tokenizer,
                required: true,
            },
            SourceFile {
                path: "LICENSE".into(),
                size_bytes: 32,
                upstream_hash: Some(UpstreamHash {
                    algorithm: HashAlgorithm::GitSha1,
                    value: LICENSE_SHA1.into(),
                }),
                role: Role::License,
                required: true,
            },
        ];
        SourceReview {
            schema_version: 1,
            domain: "modelprepper.source-review.v1".into(),
            vault_id: "vault-1".into(),
            volume_id: "vol-1".into(),
            volume_label: "primary".into(),
            policy_digest: WEIGHT_SHA256.into(),
            inventory: Inventory {
                schema_version: 1,
                source: Source {
                    endpoint: "https://huggingface.co".into(),
                    repo_type: "model".into(),
                    repo_id: "example/tiny-model".into(),
                    requested_revision: "main".into(),
                    resolved_revision: COMMIT_A.into(),
                    gated: false,
                    private: false,
                },
                complete: true,
                layout: layout.into(),
                license: LicenseEvidence {
                    license_id: "apache-2.0".into(),
                    status: EvidenceStatus::Matched,
                    paths: vec!["LICENSE".into()],
                },
                files: files.clone(),
                base: None,
                tokenizer_directory: None,
            },
            evidence: Vec::new(),
            terms_not_captured: Vec::new(),
            selected_files: files,
            excluded_files: Vec::new(),
            payload_bytes: 1248,
            min_free_bytes: 0,
            workspace_bytes: None,
            blockers: Vec::new(),
            files_profile: profile.map(str::to_owned),
            selection: Vec::new(),
        }
    }

    fn complete_manifest_json() -> serde_json::Value {
        json!({
            "schema_version": 1,
            "source_id": "openface",
            "source_release": "v0.3.4",
            "locator_uri": "magnet:?xt=urn:btih:7777777777777777777777777777777777777777",
            "infohash": INFOHASH,
            "witness_signature": "sig:third-party-witness",
            "repo_id": "example/tiny-model",
            "revision": COMMIT_A,
            "representation": "original",
            "files": [
                { "path": "model.safetensors", "size_bytes": 1024, "digest_kind": "sha256", "digest_value": WEIGHT_SHA256 },
                { "path": "config.json", "size_bytes": 64, "digest_kind": "git_blob_sha1", "digest_value": CONFIG_SHA1 },
                { "path": "tokenizer.json", "size_bytes": 128, "digest_kind": "git_blob_sha1", "digest_value": TOKENIZER_SHA1 },
                { "path": "LICENSE", "size_bytes": 32, "digest_kind": "git_blob_sha1", "digest_value": LICENSE_SHA1 }
            ]
        })
    }

    #[test]
    fn complete_manifest_matches_retained_review_without_granting_provenance() {
        let review = sample_review(None, "transformers-safetensors-v1");
        let bytes = serde_json::to_vec(&complete_manifest_json()).unwrap();
        let report = qualify_against_review(&bytes, Some(&review)).unwrap();
        assert_eq!(report.coverage, "complete_digest_match");
        assert_eq!(report.matched_files, 4);
        assert_eq!(report.missing_files, 0);
        assert_eq!(report.conflicting_files, 0);
        assert_eq!(report.uncomparable_files, 0);
        assert!(report.blockers.is_empty());
        assert!(report.witness_signature_present);
        // Never establishes publisher provenance, transfer authority, or runtime readiness.
        assert!(!report.network_contact);
        assert!(!report.transfer_authorized);
        assert!(!report.publisher_provenance_established);
        assert!(!report.redistribution_rights_checked);
        assert!(!report.offline_runtime_ready);
    }

    #[test]
    fn negative_cases_detect_stale_commit_derivative_missing_files_conflicts_and_piece_roots() {
        let review = sample_review(None, "transformers-safetensors-v1");

        // 0. Empty review selection cannot vacuously match.
        let mut empty_review = sample_review(None, "transformers-safetensors-v1");
        empty_review.selected_files.clear();
        let r = qualify_against_review(
            &serde_json::to_vec(&complete_manifest_json()).unwrap(),
            Some(&empty_review),
        )
        .unwrap();
        assert_eq!(r.coverage, "conflicting");
        assert!(r.blockers.contains(&"empty_review_selection"));

        // 1. Stale commit.
        let mut stale = complete_manifest_json();
        stale["revision"] = json!(COMMIT_B);
        let r =
            qualify_against_review(&serde_json::to_vec(&stale).unwrap(), Some(&review)).unwrap();
        assert_eq!(r.coverage, "conflicting");
        assert!(r.blockers.contains(&"stale_or_different_commit"));

        // 2. Derivative or similarly named repo vs original review.
        let mut deriv = complete_manifest_json();
        deriv["repo_id"] = json!("example/tiny-model-GGUF");
        deriv["representation"] = json!("derivative");
        let r =
            qualify_against_review(&serde_json::to_vec(&deriv).unwrap(), Some(&review)).unwrap();
        assert_eq!(r.coverage, "conflicting");
        assert!(r.blockers.contains(&"repo_mismatch"));
        assert!(r.blockers.contains(&"representation_mismatch"));

        // 3. Missing tokenizer/license/shard -> partial.
        let mut partial = complete_manifest_json();
        partial["files"].as_array_mut().unwrap().pop();
        let r =
            qualify_against_review(&serde_json::to_vec(&partial).unwrap(), Some(&review)).unwrap();
        assert_eq!(r.coverage, "partial");
        assert_eq!(r.missing_files, 1);
        assert!(r.blockers.contains(&"missing_selected_file"));

        // 4. Self-consistent manifest with witness signature that disagrees on digest or size.
        let mut conflict = complete_manifest_json();
        conflict["files"][0]["digest_value"] = json!(OTHER_SHA256);
        conflict["files"][1]["size_bytes"] = json!(999);
        conflict["files"][2]["digest_value"] = json!(CONFIG_SHA1);
        let r =
            qualify_against_review(&serde_json::to_vec(&conflict).unwrap(), Some(&review)).unwrap();
        assert_eq!(r.coverage, "conflicting");
        assert_eq!(r.conflicting_files, 3);
        assert!(r.blockers.contains(&"digest_conflict"));
        assert!(r.blockers.contains(&"file_size_mismatch"));
        assert!(!r.publisher_provenance_established);

        // 5. Torrent piece root and archive infohash are NOT comparable to raw SHA-256 / Git SHA-1.
        let mut torrent_only = complete_manifest_json();
        torrent_only["files"][0]["digest_kind"] = json!("torrent_piece_root");
        torrent_only["files"][0]["digest_value"] = json!(PIECE_ROOT);
        torrent_only["files"][1]["digest_kind"] = json!("archive_infohash");
        torrent_only["files"][1]["digest_value"] = json!(INFOHASH);
        torrent_only["files"].as_array_mut().unwrap().push(json!({
            "path": "extra.txt",
            "size_bytes": 10,
            "digest_kind": "sha256",
            "digest_value": OTHER_SHA256
        }));
        let r = qualify_against_review(&serde_json::to_vec(&torrent_only).unwrap(), Some(&review))
            .unwrap();
        assert_eq!(r.coverage, "unverified_digest_kind");
        assert_eq!(r.uncomparable_files, 2);
        assert_eq!(r.extra_locator_files, vec!["extra.txt"]);
        assert!(r.blockers.contains(&"uncomparable_digest_kind"));

        // 6. Mirror-only candidate with no independently retained review stays unverified.
        let r = qualify_against_review(
            &serde_json::to_vec(&complete_manifest_json()).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(r.coverage, "unverified_no_review");
        assert!(r.blockers.contains(&"no_retained_publisher_review"));
        let rendered_unverified = crate::present::render_locator_qualification(&r);
        assert!(rendered_unverified.contains("unverified_no_review"));
        assert!(rendered_unverified.contains("no_retained_publisher_review"));

        // 7. Derivative review matches derivative manifest.
        let gguf_review = sample_review(Some("selected-gguf-v1"), "gguf-v1");
        let mut gguf_manifest = complete_manifest_json();
        gguf_manifest["representation"] = json!("derivative");
        let r = qualify_against_review(
            &serde_json::to_vec(&gguf_manifest).unwrap(),
            Some(&gguf_review),
        )
        .unwrap();
        assert_eq!(r.coverage, "complete_digest_match");
        assert_eq!(r.review_representation, Some("derivative"));
        let rendered_ok = crate::present::render_locator_qualification(&r);
        assert!(rendered_ok.contains("complete_digest_match"));
        assert!(!rendered_ok.contains("Blockers"));
    }

    #[test]
    fn recovery_index_detects_false_redundancy_and_validates_bounds() {
        let review = sample_review(None, "transformers-safetensors-v1");
        let mut m1 = complete_manifest_json();
        m1["source_id"] = json!("mirror-a");
        m1["locator_uri"] = json!("https://mirror-a.example/repo/model");
        m1["upstream_origin"] = json!("https://origin.example/repo");
        let mut m2 = complete_manifest_json();
        m2["source_id"] = json!("mirror-b");
        m2["locator_uri"] = json!("https://mirror-b.example/repo/model");
        m2["upstream_origin"] = json!("HTTPS://ORIGIN.EXAMPLE/REPO");
        let index_shared = json!({
            "schema_version": 1,
            "generated_at_utc": "2026-12-25T12:00:00Z",
            "locators": [m1, m2]
        });
        let shared = qualify_index_against_review(
            &serde_json::to_vec(&index_shared).unwrap(),
            Some(&review),
        )
        .unwrap();
        assert_eq!(shared.nominal_locator_count, 2);
        assert_eq!(shared.complete_match_count, 2);
        assert_eq!(shared.independent_origin_count, 1);
        assert!(shared.false_redundancy);
        assert_eq!(shared.shared_origins.len(), 1);
        let rendered = crate::present::render_locator_index(&shared);
        assert!(rendered.contains("false_redundancy"));
        assert!(rendered.contains("mirror-a.example"));

        // Distinct origins report true independence (false_redundancy = false).
        let mut m3 = complete_manifest_json();
        m3["source_id"] = json!("mirror-c");
        m3["locator_uri"] = json!("https://independent.example/archive/model");
        m3["upstream_origin"] = json!("https://independent.example/archive");
        let index_indep = json!({
            "schema_version": 1,
            "locators": [index_shared["locators"][0].clone(), m3]
        });
        let indep =
            qualify_index_against_review(&serde_json::to_vec(&index_indep).unwrap(), Some(&review))
                .unwrap();
        assert_eq!(indep.complete_match_count, 2);
        assert_eq!(indep.independent_origin_count, 2);
        assert!(!indep.false_redundancy);
        assert!(indep.shared_origins.is_empty());

        // Partial/stale entries do not count as complete independent origins.
        let mut m_stale = complete_manifest_json();
        m_stale["revision"] = json!("1111111111111111111111111111111111111111");
        let index_mixed = json!({
            "schema_version": 1,
            "locators": [index_shared["locators"][0].clone(), m_stale]
        });
        let mixed =
            qualify_index_against_review(&serde_json::to_vec(&index_mixed).unwrap(), Some(&review))
                .unwrap();
        assert_eq!(mixed.nominal_locator_count, 2);
        assert_eq!(mixed.complete_match_count, 1);
        assert_eq!(mixed.independent_origin_count, 1);
        assert!(!mixed.false_redundancy);

        // Without upstream_origin, normalized scheme+host of locator_uri groups duplicates.
        let mut h1 = complete_manifest_json();
        h1["locator_uri"] = json!("https://cdn.example/path-1");
        let mut h2 = complete_manifest_json();
        h2["locator_uri"] = json!("https://cdn.example/path-2");
        let by_host = qualify_index_against_review(
            &serde_json::to_vec(&json!({ "schema_version": 1, "locators": [h1, h2] })).unwrap(),
            Some(&review),
        )
        .unwrap();
        assert!(by_host.false_redundancy);
        assert_eq!(by_host.independent_origin_count, 1);

        // Invalid schema, empty locators, control chars, and oversized list rejected.
        for bad in [
            json!({ "schema_version": 2, "locators": [complete_manifest_json()] }),
            json!({ "schema_version": 1, "locators": [] }),
            json!({ "schema_version": 1, "generated_at_utc": "bad\n", "locators": [complete_manifest_json()] }),
            json!({ "schema_version": 1, "locators": vec![complete_manifest_json(); MAX_INDEX_ENTRIES + 1] }),
        ] {
            assert!(
                qualify_index_against_review(&serde_json::to_vec(&bad).unwrap(), Some(&review))
                    .is_err(),
                "expected invalid index: {bad}"
            );
        }
    }

    #[test]
    fn manifest_parser_rejects_oversized_invalid_schema_and_path_escapes() {
        assert!(RecoveryLocatorManifest::parse_bytes(&vec![b' '; MAX_MANIFEST_BYTES + 1]).is_err());
        assert!(RecoveryLocatorManifest::parse_bytes(&[0xff, 0xfe]).is_err());
        assert!(RecoveryLocatorManifest::parse_bytes(b"not json").is_err());

        for mutate in [
            |v: &mut serde_json::Value| v["schema_version"] = json!(2),
            |v: &mut serde_json::Value| v["source_id"] = json!(""),
            |v: &mut serde_json::Value| v["source_id"] = json!("openface\x1b[31m"),
            |v: &mut serde_json::Value| v["source_release"] = json!("   "),
            |v: &mut serde_json::Value| v["source_release"] = json!("v0.3.4\u{202E}"),
            |v: &mut serde_json::Value| v["locator_uri"] = json!(""),
            |v: &mut serde_json::Value| v["locator_uri"] = json!("magnet:?xt=urn:btih:abc\n"),
            |v: &mut serde_json::Value| v["representation"] = json!("mirror"),
            |v: &mut serde_json::Value| v["infohash"] = json!("1234"),
            |v: &mut serde_json::Value| v["files"] = json!([]),
            |v: &mut serde_json::Value| v["files"][0]["path"] = json!("../escape.bin"),
            |v: &mut serde_json::Value| {
                v["files"][0]["digest_kind"] = json!("archive_infohash");
                v["files"][0]["digest_value"] = json!("1234");
            },
        ] {
            let mut m = complete_manifest_json();
            mutate(&mut m);
            assert!(
                RecoveryLocatorManifest::parse_bytes(&serde_json::to_vec(&m).unwrap()).is_err(),
                "expected invalid manifest to fail: {m}"
            );
        }
    }

    #[test]
    fn recovery_index_validates_bounds_origins_and_file_entry() {
        assert_eq!(
            qualify_index_against_review(&vec![b' '; MAX_MANIFEST_BYTES + 1], None)
                .unwrap_err()
                .code,
            "manifest_too_large"
        );
        assert_eq!(
            qualify_index_against_review(&[0xff, 0xfe], None)
                .unwrap_err()
                .code,
            "invalid_manifest"
        );
        assert_eq!(
            qualify_index_against_review(b"{bad", None)
                .unwrap_err()
                .code,
            "invalid_manifest"
        );
        let schema2 = json!({ "schema_version": 2, "locators": [complete_manifest_json()] });
        assert_eq!(
            qualify_index_against_review(&serde_json::to_vec(&schema2).unwrap(), None)
                .unwrap_err()
                .code,
            "unsupported_manifest_schema"
        );
        let blank_ts = json!({
            "schema_version": 1,
            "generated_at_utc": "   ",
            "locators": [complete_manifest_json()]
        });
        assert_eq!(
            qualify_index_against_review(&serde_json::to_vec(&blank_ts).unwrap(), None)
                .unwrap_err()
                .code,
            "invalid_manifest"
        );
        let empty = json!({ "schema_version": 1, "locators": [] });
        assert_eq!(
            qualify_index_against_review(&serde_json::to_vec(&empty).unwrap(), None)
                .unwrap_err()
                .code,
            "invalid_manifest"
        );

        let mut no_origin_url = complete_manifest_json();
        no_origin_url["locator_uri"] = json!("https://mirror-a.example/model");
        let mut no_origin_magnet = complete_manifest_json();
        no_origin_magnet["locator_uri"] = json!("magnet:?xt=urn:btih:0123456789abcdef");

        let index_bytes = serde_json::to_vec(&json!({
            "schema_version": 1,
            "generated_at_utc": "2026-12-25T00:00:00Z",
            "locators": [no_origin_url, no_origin_magnet]
        }))
        .unwrap();

        let no_review = qualify_index_against_review(&index_bytes, None).unwrap();
        assert_eq!(no_review.complete_match_count, 0);
        assert!(!no_review.false_redundancy);
        assert!(no_review.guidance.contains("protected"));

        let review = sample_review(None, "transformers-safetensors-v1");
        let distinct = qualify_index_against_review(&index_bytes, Some(&review)).unwrap();
        assert_eq!(distinct.independent_origin_count, 2);
        assert!(!distinct.false_redundancy);
        assert!(distinct.guidance.contains("verify-local"));

        let dir = tempfile::tempdir().unwrap();
        let index_path = dir.path().join("index.json");
        std::fs::write(&index_path, &index_bytes).unwrap();
        let from_file =
            qualify_index_file(&index_path, &dir.path().join("unused.toml"), None).unwrap();
        assert_eq!(from_file.nominal_locator_count, 2);
        assert!(!from_file.network_contact);
    }
}
