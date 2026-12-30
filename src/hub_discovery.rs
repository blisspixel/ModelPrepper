//! Bounded, paginated Hugging Face model discovery with saved snapshots (M8, Wave 65).
//!
//! Executes an explicit user-supplied query with hard per-page size, page-count, and
//! candidate ceilings, preserving exact retrieval order and recording query parameters
//! and UTC timestamp. Treats interrupted scans as partial and never infers model removal
//! from an absent candidate. Popularity and card metadata can inform review; they never
//! verify licenses or approve a transfer.

mod batch;
mod comparison;
mod date;
pub(crate) mod history;
pub(crate) mod inbox;
pub(crate) mod refresh;
pub use comparison::{DiscoveryChange, DiscoveryComparison, RevisionChange, compare_snapshots};

use crate::http::Http;
use crate::validation::{normalize_repo, validate_hex};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use url::Url;

/// Maximum response bytes accepted for one discovery page (1 MiB).
pub const MAX_PAGE_BYTES: u64 = 1024 * 1024;

/// Maximum snapshot file size accepted when loading from disk (4 MiB).
pub const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;

/// Maximum candidates per page (1..=100).
pub const MAX_LIMIT_PER_PAGE: u32 = 100;

/// Maximum pages fetched in one bounded run (1..=5).
pub const MAX_PAGES_PER_RUN: u32 = 5;

/// Maximum total candidates kept in one snapshot.
pub const MAX_TOTAL_CANDIDATES: usize = 500;

/// Explicit chronological ordering requests revision-aware schema 2.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum DiscoverySort {
    Created,
    Modified,
}

impl DiscoverySort {
    pub fn field(self) -> &'static str {
        match self {
            Self::Created => "createdAt",
            Self::Modified => "lastModified",
        }
    }
}

const MAX_TAGS_PER_CANDIDATE: usize = 16;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    pub limit: u32,
    pub max_pages: u32,
}

impl DiscoveryQuery {
    pub fn validate(&self) -> Result<()> {
        for term in [&self.search, &self.author, &self.filter]
            .into_iter()
            .flatten()
        {
            if term.len() > 120
                || sanitize_short(term, 120) != term.trim()
                || term.chars().any(char::is_control)
            {
                return Err(Error::new(
                    "invalid_discovery_query",
                    "use short search terms without control or direction codes",
                ));
            }
        }
        let has_term = self.search.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.author.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.filter.as_deref().is_some_and(|s| !s.trim().is_empty());
        if !has_term {
            return Err(Error::new(
                "invalid_discovery_query",
                "specify at least one of --search, --author, or --filter",
            ));
        }
        if let Some(s) = &self.search
            && s.trim().len() > 120
        {
            return Err(Error::new(
                "invalid_discovery_query",
                "search query must be at most 120 characters",
            ));
        }
        if let Some(a) = &self.author
            && a.trim().len() > 80
        {
            return Err(Error::new(
                "invalid_discovery_query",
                "author filter must be at most 80 characters",
            ));
        }
        if let Some(f) = &self.filter
            && f.trim().len() > 80
        {
            return Err(Error::new(
                "invalid_discovery_query",
                "tag filter must be at most 80 characters",
            ));
        }
        if self.limit == 0 || self.limit > MAX_LIMIT_PER_PAGE {
            return Err(Error::new(
                "invalid_discovery_query",
                format!("limit must be between 1 and {MAX_LIMIT_PER_PAGE}"),
            ));
        }
        if self.max_pages == 0 || self.max_pages > MAX_PAGES_PER_RUN {
            return Err(Error::new(
                "invalid_discovery_query",
                format!("max_pages must be between 1 and {MAX_PAGES_PER_RUN}"),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryCandidate {
    pub position: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likes: Option<u64>,
    pub gated: bool,
    pub private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DiscoverySnapshot {
    pub schema_version: u32,
    pub retrieved_at_utc: String,
    pub publisher_host: String,
    pub network_route: String,
    pub query: DiscoveryQuery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<DiscoverySort>,
    pub pages_fetched: u32,
    pub partial: bool,
    pub truncated_at_page_limit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted_reason: Option<String>,
    pub candidates: Vec<DiscoveryCandidate>,
    pub ranked: bool,
    pub absence_implies_removal: bool,
    pub license_verified: bool,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub guidance: String,
}

const CANONICAL_GUIDANCE: &str = "Discovery snapshot only. Popularity and tags inform review; resolve shortlisted repos individually with `modelprepper add <repo> --review` before any approval.";

/// Execute a bounded, paginated Hugging Face model discovery query over the configured route.
pub fn discover_hub(query: &DiscoveryQuery, proxy: Option<&str>) -> Result<DiscoverySnapshot> {
    discover_sorted(query, proxy, None)
}

pub fn discover_sorted(
    query: &DiscoveryQuery,
    proxy: Option<&str>,
    sort: Option<DiscoverySort>,
) -> Result<DiscoverySnapshot> {
    query.validate()?;
    let http = Http::routed(proxy)?;
    let route = crate::network::label(proxy).to_owned();
    let origin = Url::parse("https://huggingface.co")
        .map_err(|e| Error::new("invalid_url", e.to_string()))?;
    scan(&http, &origin, &route, query, sort)
}

fn scan(
    http: &Http,
    origin: &Url,
    network_route: &str,
    query: &DiscoveryQuery,
    sort: Option<DiscoverySort>,
) -> Result<DiscoverySnapshot> {
    scan_with_policy(http, origin, network_route, query, sort, false)
}

fn initial_url(origin: &Url, query: &DiscoveryQuery, sort: Option<DiscoverySort>) -> Result<Url> {
    query.validate()?;
    let mut url = origin
        .join("/api/models")
        .map_err(|e| Error::new("invalid_url", e.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(search) = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            pairs.append_pair("search", search);
        }
        if let Some(author) = query
            .author
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            pairs.append_pair("author", author);
        }
        if let Some(filter) = query
            .filter
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            pairs.append_pair("filter", filter);
        }
        pairs.append_pair("limit", &query.limit.to_string());
        if let Some(sort) = sort {
            pairs
                .append_pair("sort", sort.field())
                .append_pair("direction", "-1");
            for field in [
                "sha",
                "createdAt",
                "lastModified",
                "private",
                "gated",
                "pipeline_tag",
                "tags",
            ] {
                pairs.append_pair("expand[]", field);
            }
        }
    }

    Ok(url)
}

/// One bounded author window. Keep duplicate observations for conflict checks
/// before any caller picks a revision. Never follow pagination links here.
pub(crate) fn chronological_window(
    http: &Http,
    origin: &Url,
    query: &DiscoveryQuery,
    sort: DiscoverySort,
) -> Result<Vec<DiscoveryCandidate>> {
    let url = initial_url(origin, query, Some(sort))?;
    let (body, _) = http.get_with_link(&url, MAX_PAGE_BYTES, true)?;
    parse_page_bounded(&body, true, query.limit as usize)
}

fn scan_with_policy(
    http: &Http,
    origin: &Url,
    network_route: &str,
    query: &DiscoveryQuery,
    sort: Option<DiscoverySort>,
    batch: bool,
) -> Result<DiscoverySnapshot> {
    let url = initial_url(origin, query, sort)?;
    let expected_origin = origin.origin().ascii_serialization();
    let publisher_host = origin.host_str().unwrap_or("huggingface.co").to_owned();
    let mut candidates = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut pages_fetched = 0u32;
    let mut partial = false;
    let mut truncated_at_page_limit = false;
    let mut interrupted_reason: Option<String> = None;
    let mut next_url = Some(url);

    while let Some(current_url) = next_url.take() {
        let fetched = http.get_with_link(&current_url, MAX_PAGE_BYTES, batch);
        let (body, link_header) = match fetched {
            Ok(pair) => pair,
            Err(error) => {
                if batch || pages_fetched == 0 {
                    return Err(error);
                }
                partial = true;
                interrupted_reason = Some(format!("{}: {}", error.code, error.message));
                break;
            }
        };
        let page_items = match parse_page(&body, sort.is_some()) {
            Ok(items) => items,
            Err(error) => {
                if batch || pages_fetched == 0 {
                    return Err(error);
                }
                partial = true;
                interrupted_reason = Some(format!("{}: {}", error.code, error.message));
                break;
            }
        };

        if batch && page_items.len() > query.limit as usize {
            return Err(Error::new(
                "invalid_discovery_response",
                "publisher exceeded the requested page size",
            ));
        }
        pages_fetched += 1;
        let mut hit_candidate_cap = false;
        for mut item in page_items {
            if candidates.len() >= MAX_TOTAL_CANDIDATES {
                hit_candidate_cap = true;
                truncated_at_page_limit = true;
                partial = true;
                break;
            }
            if seen.insert(item.repo_id.clone()) {
                item.position = candidates.len();
                candidates.push(item);
            }
        }

        if let Some(link) = link_header.as_deref()
            && let Some(raw_next) = parse_next_link(link)
        {
            match validate_next_page_url(origin, &expected_origin, &raw_next) {
                Ok(validated) => {
                    if hit_candidate_cap
                        || pages_fetched >= query.max_pages
                        || candidates.len() >= MAX_TOTAL_CANDIDATES
                    {
                        truncated_at_page_limit = true;
                        partial = true;
                    } else {
                        next_url = Some(validated);
                    }
                }
                Err(error) if batch => return Err(error),
                Err(error) => {
                    partial = true;
                    interrupted_reason = Some(format!("{}: {}", error.code, error.message));
                }
            }
        }
    }

    Ok(DiscoverySnapshot {
        schema_version: if sort.is_some() { 2 } else { 1 },
        sort,
        retrieved_at_utc: current_utc_timestamp(),
        publisher_host,
        network_route: network_route.to_owned(),
        query: query.clone(),
        pages_fetched,
        partial,
        truncated_at_page_limit,
        interrupted_reason,
        candidates,
        ranked: false,
        absence_implies_removal: false,
        license_verified: false,
        transfer_authorized: false,
        network_contact: true,
        guidance: CANONICAL_GUIDANCE.into(),
    })
}

/// Write a discovery snapshot to a new file atomically without following symlinks or overwriting.
pub fn save_snapshot(path: &Path, snapshot: &DiscoverySnapshot) -> Result<()> {
    save_json(path, snapshot)
}

fn save_json(path: &Path, snapshot: &impl Serialize) -> Result<()> {
    let raw = path
        .to_str()
        .ok_or_else(|| Error::new("snapshot_write_failed", "snapshot path must be valid UTF-8"))?;
    if raw.chars().any(char::is_control)
        || raw
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::new(
            "snapshot_write_failed",
            "snapshot path cannot contain control characters or dot segments",
        ));
    }
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| Error::new("snapshot_write_failed", e.to_string()))?
            .join(path)
    };
    let leaf = full
        .file_name()
        .ok_or_else(|| Error::new("snapshot_write_failed", "snapshot path must name a file"))?;
    let parent = full.parent().ok_or_else(|| {
        Error::new(
            "snapshot_write_failed",
            "snapshot path has no parent directory",
        )
    })?;
    for ancestor in parent.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if crate::vault::is_link_or_reparse(&meta) => {
                return Err(Error::new(
                    "symlink_rejected",
                    "snapshot destination directory cannot be or have symlink or reparse-point ancestors",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::new(
                    "snapshot_write_failed",
                    format!("cannot access {}: {error}", ancestor.display()),
                ));
            }
        }
    }
    let parent_meta = fs::symlink_metadata(parent).map_err(|error| {
        Error::new(
            "snapshot_write_failed",
            format!("cannot access {}: {error}", parent.display()),
        )
    })?;
    if !parent_meta.is_dir() {
        return Err(Error::new(
            "snapshot_write_failed",
            "snapshot destination parent must be a directory",
        ));
    }
    let canonical_parent = parent.canonicalize().map_err(|error| {
        Error::new(
            "snapshot_write_failed",
            format!("cannot resolve {}: {error}", parent.display()),
        )
    })?;
    let target = canonical_parent.join(leaf);
    match fs::symlink_metadata(&target) {
        Ok(meta) if crate::vault::is_link_or_reparse(&meta) => {
            return Err(Error::new(
                "symlink_rejected",
                "snapshot destination file cannot be a symlink or reparse point",
            ));
        }
        Ok(_) => {
            return Err(Error::new(
                "snapshot_write_failed",
                format!("{} already exists", path.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::new(
                "snapshot_write_failed",
                format!("cannot inspect {}: {error}", path.display()),
            ));
        }
    }
    let encoded = serde_json::to_vec_pretty(snapshot)
        .map_err(|e| Error::new("serialize_failed", e.to_string()))?;
    let mut temp = tempfile::NamedTempFile::new_in(&canonical_parent).map_err(|error| {
        Error::new(
            "snapshot_write_failed",
            format!("cannot create {}: {error}", path.display()),
        )
    })?;
    temp.write_all(&encoded)
        .and_then(|()| temp.write_all(b"\n"))
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|error| {
            Error::new(
                "snapshot_write_failed",
                format!("cannot write {}: {error}", path.display()),
            )
        })?;
    temp.persist_noclobber(&target).map_err(|error| {
        Error::new(
            "snapshot_write_failed",
            format!("cannot write {}: {}", path.display(), error.error),
        )
    })?;
    Ok(())
}

/// Load and validate an unordered schema-1 or chronological schema-2 snapshot offline.
pub fn load_snapshot(path: &Path) -> Result<DiscoverySnapshot> {
    load(path, false)
}

fn load(path: &Path, for_inbox: bool) -> Result<DiscoverySnapshot> {
    let meta = fs::symlink_metadata(path).map_err(|error| {
        Error::new(
            "snapshot_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    if crate::vault::is_link_or_reparse(&meta) {
        return Err(Error::new(
            "symlink_rejected",
            "discovery snapshot cannot be a symlink or reparse point",
        ));
    }
    if !meta.is_file() {
        return Err(Error::new(
            "snapshot_unreadable",
            format!("{} is not a regular file", path.display()),
        ));
    }
    let file = std::fs::File::open(path).map_err(|error| {
        Error::new(
            "snapshot_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_SNAPSHOT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            Error::new(
                "snapshot_unreadable",
                format!("cannot read {}: {error}", path.display()),
            )
        })?;
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(Error::new(
            "snapshot_too_large",
            format!("discovery snapshot exceeds {MAX_SNAPSHOT_BYTES} byte limit"),
        ));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        Error::new(
            "invalid_discovery_snapshot",
            "discovery snapshot must be valid UTF-8",
        )
    })?;
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut snapshot: DiscoverySnapshot = serde_json::from_str(stripped).map_err(|error| {
        Error::new(
            "invalid_discovery_snapshot",
            format!("cannot parse discovery snapshot: {error}"),
        )
    })?;
    if !matches!(
        (snapshot.schema_version, snapshot.sort),
        (1, None) | (2, Some(_))
    ) {
        return Err(Error::new(
            "unsupported_discovery_schema",
            format!(
                "unsupported discovery schema or ordering for version {}",
                snapshot.schema_version
            ),
        ));
    }
    // Check the original host before display sanitization or legacy defaults.
    if for_inbox && snapshot.publisher_host != "huggingface.co" {
        return Err(Error::new(
            "invalid_discovery_snapshot",
            "inbox requires chronological huggingface.co snapshots",
        ));
    }
    snapshot.query.validate()?;
    if snapshot.candidates.len() > MAX_TOTAL_CANDIDATES {
        return Err(Error::new(
            "invalid_discovery_snapshot",
            format!("discovery snapshot exceeds {MAX_TOTAL_CANDIDATES} candidate limit"),
        ));
    }
    let mut seen = BTreeSet::new();
    for (idx, cand) in snapshot.candidates.iter_mut().enumerate() {
        cand.position = idx;
        cand.repo_id = normalize_repo(&cand.repo_id)?;
        if !seen.insert(cand.repo_id.clone())
            || (snapshot.sort.is_none() && (cand.commit.is_some() || cand.created_at.is_some()))
            || cand
                .commit
                .as_deref()
                .is_some_and(|s| validate_hex(s, 40).is_err())
        {
            return Err(Error::new(
                "invalid_discovery_snapshot",
                "duplicate repository or invalid revision metadata",
            ));
        }
        if for_inbox {
            // A malformed timestamp cannot justify filtering an observation out.
            for field in [&mut cand.created_at, &mut cand.last_modified] {
                if !field.as_deref().is_some_and(valid_timestamp) {
                    *field = None;
                }
            }
        }
        cand.created_at = cand
            .created_at
            .as_deref()
            .map(|v| sanitize_short(v, 40))
            .filter(|s| !s.is_empty());
        cand.pipeline_tag = cand
            .pipeline_tag
            .as_deref()
            .filter(|tag| !for_inbox || inbox::valid_tag(tag))
            .map(|s| sanitize_short(s, 64))
            .filter(|s| !s.is_empty());
        cand.last_modified = cand
            .last_modified
            .as_deref()
            .map(|s| sanitize_short(s, 64))
            .filter(|s| !s.is_empty());
        cand.tags = cand
            .tags
            .iter()
            .map(|t| sanitize_short(t, 64))
            .filter(|t| !t.is_empty())
            .take(MAX_TAGS_PER_CANDIDATE)
            .collect();
    }
    let retrieved = sanitize_short(&snapshot.retrieved_at_utc, 64);
    if for_inbox && retrieved != snapshot.retrieved_at_utc {
        return Err(Error::new(
            "invalid_discovery_snapshot",
            "invalid observation timestamp",
        ));
    }
    snapshot.retrieved_at_utc = retrieved;
    let host = sanitize_short(&snapshot.publisher_host, 128);
    snapshot.publisher_host = if host.is_empty() {
        "huggingface.co".into()
    } else {
        host
    };
    let route = sanitize_short(&snapshot.network_route, 32);
    snapshot.network_route = if route.is_empty() {
        "offline".into()
    } else {
        route
    };
    if for_inbox {
        // Preserve interruption evidence even when sanitizing an empty reason.
        snapshot.partial |= snapshot.interrupted_reason.is_some();
        if snapshot.pages_fetched > MAX_PAGES_PER_RUN {
            return Err(Error::new(
                "invalid_discovery_snapshot",
                "scan exceeds page ceiling",
            ));
        }
    }
    snapshot.interrupted_reason = snapshot
        .interrupted_reason
        .as_deref()
        .map(|s| sanitize_short(s, 256))
        .filter(|s| !s.is_empty());
    snapshot.partial |= snapshot.truncated_at_page_limit || snapshot.interrupted_reason.is_some();
    snapshot.pages_fetched = snapshot.pages_fetched.min(MAX_PAGES_PER_RUN);
    // Offline load never contacts the network, trusts forged guidance, or grants authority.
    snapshot.network_contact = false;
    snapshot.ranked = false;
    snapshot.absence_implies_removal = false;
    snapshot.license_verified = false;
    snapshot.transfer_authorized = false;
    snapshot.guidance = CANONICAL_GUIDANCE.into();
    Ok(snapshot)
}

fn valid_timestamp(value: &str) -> bool {
    value.len() <= 40 && date::utc_day(value).is_some()
}

fn parse_page(bytes: &[u8], ordered: bool) -> Result<Vec<DiscoveryCandidate>> {
    parse_page_bounded(bytes, ordered, usize::MAX)
}

fn parse_page_bounded(
    bytes: &[u8],
    ordered: bool,
    limit: usize,
) -> Result<Vec<DiscoveryCandidate>> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| {
        Error::new(
            "invalid_discovery_response",
            "discovery page is not valid JSON",
        )
    })?;
    let arr = value.as_array().ok_or_else(|| {
        Error::new(
            "invalid_discovery_response",
            "discovery page must be a JSON array",
        )
    })?;
    if arr.len() > limit {
        return Err(Error::new(
            "invalid_discovery_response",
            "publisher exceeded the requested page size",
        ));
    }
    let mut out = Vec::with_capacity(arr.len().min(MAX_TOTAL_CANDIDATES));
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(raw_id) = obj.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Ok(repo_id) = normalize_repo(raw_id) else {
            continue;
        };
        let pipeline_tag = obj
            .get("pipeline_tag")
            .and_then(serde_json::Value::as_str)
            .filter(|tag| !ordered || inbox::valid_tag(tag))
            .map(|s| sanitize_short(s, 64))
            .filter(|s| !s.is_empty());
        let downloads = obj.get("downloads").and_then(serde_json::Value::as_u64);
        let likes = obj.get("likes").and_then(serde_json::Value::as_u64);
        if ordered
            && (!obj.get("private").is_some_and(|v| v.is_boolean())
                || !obj.get("gated").is_some_and(|v| {
                    v.is_boolean() || matches!(v.as_str(), Some("auto" | "manual"))
                }))
        {
            return Err(Error::new(
                "invalid_discovery_response",
                "missing or unknown access flags in chronological results",
            ));
        }
        let gated = match obj.get("gated") {
            Some(serde_json::Value::Bool(b)) => *b,
            Some(serde_json::Value::String(s)) => !s.is_empty() && s != "false",
            _ => false,
        };
        let private = obj
            .get("private")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let last_modified = obj
            .get("lastModified")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !ordered || valid_timestamp(s))
            .map(|s| sanitize_short(s, 40))
            .filter(|s| !s.is_empty());
        let tags = obj
            .get("tags")
            .and_then(serde_json::Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(|s| sanitize_short(s, 48))
                    .filter(|s| !s.is_empty())
                    .take(MAX_TAGS_PER_CANDIDATE)
                    .collect()
            })
            .unwrap_or_default();
        let (commit, created_at) = if ordered {
            let commit = obj
                .get("sha")
                .and_then(|v| v.as_str())
                .filter(|s| validate_hex(s, 40).is_ok())
                .map(str::to_owned);
            let created = obj
                .get("createdAt")
                .and_then(|v| v.as_str())
                .filter(|s| valid_timestamp(s))
                .map(str::to_owned);
            (commit, created)
        } else {
            (None, None)
        };
        out.push(DiscoveryCandidate {
            position: 0,
            commit,
            created_at,
            repo_id,
            pipeline_tag,
            downloads,
            likes,
            gated,
            private,
            last_modified,
            tags,
        });
    }
    Ok(out)
}

fn parse_next_link(header: &str) -> Option<String> {
    let mut rest = header;
    while let Some(open) = rest.find('<') {
        let after_open = &rest[open + 1..];
        let close = after_open.find('>')?;
        let url_part = after_open[..close].trim();
        let after_close = &after_open[close + 1..];
        let params_end = after_close.find('<').unwrap_or(after_close.len());
        let params = &after_close[..params_end];
        let is_next = params.split(';').any(|seg| {
            let Some((k, v)) = seg.split_once('=') else {
                return false;
            };
            if !k.trim().eq_ignore_ascii_case("rel") {
                return false;
            }
            let val = v
                .trim()
                .trim_end_matches(',')
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            val.split_whitespace()
                .any(|tok| tok.eq_ignore_ascii_case("next"))
        });
        if is_next && !url_part.is_empty() {
            return Some(url_part.to_owned());
        }
        rest = &after_close[params_end..];
    }
    None
}

fn validate_next_page_url(origin: &Url, expected_origin: &str, raw_next: &str) -> Result<Url> {
    let parsed = origin.join(raw_next).map_err(|_| {
        Error::new(
            "untrusted_pagination_link",
            "pagination Link header is not a valid URL",
        )
    })?;
    if parsed.origin().ascii_serialization() != expected_origin
        || parsed.path() != "/api/models"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(Error::new(
            "untrusted_pagination_link",
            "pagination Link header points outside the expected /api/models origin",
        ));
    }
    Ok(parsed)
}

fn sanitize_short(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061C}'
                        | '\u{200E}'
                        | '\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn current_utc_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    utc_timestamp(secs)
}

pub(crate) fn utc_timestamp(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Server;
    use serde_json::json;

    fn discover_at(
        http: &Http,
        origin: &Url,
        route: &str,
        query: &DiscoveryQuery,
    ) -> Result<DiscoverySnapshot> {
        scan(http, origin, route, query, None)
    }

    #[test]
    fn malformed_publisher_dates_cannot_become_cutoffs_after_sanitization() {
        let rows = parse_page(br#"[{"id":"example/candidate","private":false,"gated":false,"lastModified":"2026-12-01T00:00:00Z ","createdAt":"2026-12-01T00:00:00Z\n"}]"#, true).unwrap();
        assert_eq!(rows[0].last_modified, None);
        assert_eq!(rows[0].created_at, None);
    }

    #[test]
    fn chronological_scans_record_revisions_and_compare_only_observations() {
        let query = DiscoveryQuery {
            author: Some("sample".into()),
            filter: None,
            search: None,
            limit: 20,
            max_pages: 1,
        };
        let row = |name: &str, digit: &str| {
            json!({
                "id":format!("sample/{name}"), "sha": digit.repeat(40), "createdAt":"2026-12-18T01:02:03.000Z",
                "lastModified":"2026-12-20T01:02:03.000Z", "gated":false,"private":false
            })
        };
        let mut gated = row("gate", "a");
        gated["gated"] = json!("manual");
        let before = [
            row("gate", "a"),
            row("left", "b"),
            row("same", "c"),
            row("edit", "d"),
            row("missing", "e"),
        ];
        let after = [
            row("fresh", "f"),
            row("same", "c"),
            row("edit", "a"),
            gated,
            row("missing", "?"),
        ];
        let server = Server::new(vec![
            http_json(&serde_json::to_vec(&before).unwrap(), &[]),
            http_json(
                &serde_json::to_vec(&after).unwrap(),
                &[("Link", "</api/models?cursor=2>; rel=\"next\"")],
            ),
            http_json(b"[]", &[]),
        ]);
        let http = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        let run = |order| scan(&http, &origin, "direct", &query, Some(order)).unwrap();
        let old = run(DiscoverySort::Modified);
        let new = run(DiscoverySort::Modified);
        let created = run(DiscoverySort::Created);
        let requests = server.finish();
        assert!(requests[0].contains("sort=lastModified&direction=-1"));
        assert!(requests[0].contains("expand%5B%5D=sha"));
        assert!(requests[2].contains("sort=createdAt"));
        assert_eq!(new.schema_version, 2);
        assert_eq!(
            new.candidates[0].created_at.as_deref(),
            Some("2026-12-18T01:02:03.000Z")
        );
        assert!(crate::present::render_hub_discovery(&new).contains("lastModified 2026-12-20"));
        assert!(compare_snapshots(&old, &created).is_err());
        let diff = compare_snapshots(&old, &new).unwrap();
        assert!(diff.network_contact && diff.current_partial && !diff.previous_partial);
        assert_eq!(
            (diff.unchanged, diff.not_observed, diff.changes.len()),
            (1, 1, 4)
        );
        let rows = &diff.changes;
        assert!(matches!(rows[0].revision, RevisionChange::NewlyObserved));
        assert!(matches!(rows[1].revision, RevisionChange::CommitChanged));
        assert_eq!(rows[1].previous_commit, Some("d".repeat(40).as_str()));
        assert!(matches!(rows[2].revision, RevisionChange::SameCommit));
        assert!(rows[2].access_flags_changed && rows[2].candidate.gated);
        assert!(matches!(rows[3].revision, RevisionChange::Unknown));
        let body = crate::present::render_discovery_comparison(&diff);
        assert!(body.contains("Partial scan") && body.contains("access flags changed"));
        assert!(!body.contains("sample/left"));
        assert!(
            !diff.transfer_authorized && !diff.license_verified && !diff.absence_implies_removal
        );
        assert!(parse_page(br#"[{"id":"sample/one"}]"#, true).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("scan.json");
        save_snapshot(&path, &new).unwrap();
        let loaded = load_snapshot(&path).unwrap();
        assert!(!compare_snapshots(&old, &loaded).unwrap().network_contact);
        assert_eq!(new.candidates, loaded.candidates);
    }

    fn http_json(body: &[u8], extra_headers: &[(&str, &str)]) -> Vec<u8> {
        let mut head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in extra_headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("Connection: close\r\n\r\n");
        let mut out = head.into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn http_status(code: u16) -> Vec<u8> {
        format!("HTTP/1.1 {code} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes()
    }

    #[test]
    fn paginated_discovery_preserves_order_handles_interruption_and_saves_snapshot() {
        let page1_body = serde_json::to_vec(&json!([
            {
                "id": "Qwen/Qwen2.5-0.5B-Instruct",
                "pipeline_tag": "text-generation",
                "downloads": 100,
                "likes": 10,
                "gated": false,
                "private": false,
                "lastModified": "2026-12-10T00:00:00Z",
                "tags": ["safetensors", "text-generation"]
            },
            {
                "id": "HuggingFaceTB/SmolLM2-135M-Instruct",
                "pipeline_tag": "text-generation",
                "downloads": 5000,
                "likes": 50,
                "gated": "auto",
                "private": false
            }
        ]))
        .unwrap();
        let page2_body = serde_json::to_vec(&json!([
            {
                "id": "Qwen/Qwen2.5-0.5B-Instruct",
                "downloads": 100
            },
            {
                "id": "Qwen/Qwen2.5-3B-Instruct",
                "downloads": 200,
                "likes": 25
            }
        ]))
        .unwrap();

        let server = Server::new(vec![
            http_json(
                &page1_body,
                &[(
                    "Link",
                    "</api/models?search=qwen&limit=2&cursor=p2>; rel=\"next\"",
                )],
            ),
            http_json(&page2_body, &[]),
        ]);
        let http = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        let query = DiscoveryQuery {
            search: Some("qwen".into()),
            author: None,
            filter: None,
            limit: 2,
            max_pages: 3,
        };
        let snap = discover_at(&http, &origin, "direct", &query).unwrap();
        server.finish();

        assert_eq!(snap.pages_fetched, 2);
        assert!(!snap.partial);
        assert!(!snap.truncated_at_page_limit);
        assert!(!snap.ranked);
        assert!(!snap.absence_implies_removal);
        assert!(!snap.license_verified);
        assert!(!snap.transfer_authorized);
        assert_eq!(snap.candidates.len(), 3);
        // Preserves exact retrieval order (does not re-rank by downloads).
        assert_eq!(snap.candidates[0].repo_id, "Qwen/Qwen2.5-0.5B-Instruct");
        assert_eq!(
            snap.candidates[1].repo_id,
            "HuggingFaceTB/SmolLM2-135M-Instruct"
        );
        assert!(snap.candidates[1].gated);
        assert_eq!(snap.candidates[2].repo_id, "Qwen/Qwen2.5-3B-Instruct");

        // Save snapshot (create_new refuses overwrite) and load offline.
        let dir = tempfile::tempdir().unwrap();
        let dir_root = std::fs::canonicalize(dir.path()).unwrap();
        let path = dir_root.join("discovery-snapshot.json");
        save_snapshot(&path, &snap).unwrap();
        assert!(save_snapshot(&path, &snap).is_err());

        let loaded = load_snapshot(&path).unwrap();
        for term in ["abc\u{202e}", "abc\n", &format!("abc{}", " ".repeat(120))] {
            let mut query = loaded.query.clone();
            query.search = Some(term.into());
            assert!(query.validate().is_err());
        }
        assert!(!loaded.network_contact);
        assert_eq!(loaded.candidates.len(), 3);

        let rendered = crate::present::render_hub_discovery(&loaded);
        assert!(rendered.contains("Hub discovery snapshot"));
        assert!(rendered.contains("Qwen/Qwen2.5-0.5B-Instruct"));
    }

    #[test]
    fn interrupted_second_page_and_off_origin_link_mark_partial() {
        let p1 = serde_json::to_vec(&json!([{"id": "example/alpha"}])).unwrap();

        // 1. Page 2 returns HTTP 503 -> returns page 1 candidates with partial = true.
        let srv_err = Server::new(vec![
            http_json(
                &p1,
                &[(
                    "Link",
                    "</api/models?author=example&limit=1&cursor=2>; rel=\"next\"",
                )],
            ),
            http_status(503),
        ]);
        let q = DiscoveryQuery {
            search: None,
            author: Some("example".into()),
            filter: None,
            limit: 1,
            max_pages: 2,
        };
        let partial_snap = discover_at(
            &Http::fixture(&srv_err.origin),
            &Url::parse(&srv_err.origin).unwrap(),
            "direct",
            &q,
        )
        .unwrap();
        srv_err.finish();
        assert!(partial_snap.partial);
        assert_eq!(partial_snap.pages_fetched, 1);
        assert_eq!(partial_snap.candidates.len(), 1);
        assert!(partial_snap.interrupted_reason.is_some());

        // 2. Off-origin Link header is refused and marks scan partial without contacting evil host.
        let srv_evil = Server::new(vec![http_json(
            &p1,
            &[(
                "Link",
                "<https://evil.example/api/models?page=2>; rel=\"next\"",
            )],
        )]);
        let q2 = DiscoveryQuery {
            search: None,
            author: None,
            filter: Some("gguf".into()),
            limit: 1,
            max_pages: 2,
        };
        let evil_snap = discover_at(
            &Http::fixture(&srv_evil.origin),
            &Url::parse(&srv_evil.origin).unwrap(),
            "direct",
            &q2,
        )
        .unwrap();
        srv_evil.finish();
        assert!(evil_snap.partial);
        assert!(
            evil_snap
                .interrupted_reason
                .as_deref()
                .unwrap()
                .contains("untrusted_pagination_link")
        );

        // 3. Hitting max_pages when rel="next" exists marks truncated_at_page_limit + partial.
        let srv_cap = Server::new(vec![http_json(
            &p1,
            &[(
                "Link",
                "</api/models?filter=gguf&limit=1&cursor=2>; rel=\"next\"",
            )],
        )]);
        let q_cap = DiscoveryQuery {
            search: None,
            author: None,
            filter: Some("gguf".into()),
            limit: 1,
            max_pages: 1,
        };
        let cap_snap = discover_at(
            &Http::fixture(&srv_cap.origin),
            &Url::parse(&srv_cap.origin).unwrap(),
            "direct",
            &q_cap,
        )
        .unwrap();
        srv_cap.finish();
        assert!(cap_snap.partial);
        assert!(cap_snap.truncated_at_page_limit);

        // 4. Page-1 HTTP error and page-2 invalid JSON.
        let srv_fail1 = Server::new(vec![http_status(500)]);
        assert!(
            discover_at(
                &Http::fixture(&srv_fail1.origin),
                &Url::parse(&srv_fail1.origin).unwrap(),
                "direct",
                &q_cap,
            )
            .is_err()
        );
        srv_fail1.finish();

        let srv_bad2 = Server::new(vec![
            http_json(
                &p1,
                &[(
                    "Link",
                    "</api/models?filter=a,b&cursor=2>; rel=\"prev next\"",
                )],
            ),
            http_json(b"{not-an-array}", &[]),
        ]);
        let bad2 = discover_at(
            &Http::fixture(&srv_bad2.origin),
            &Url::parse(&srv_bad2.origin).unwrap(),
            "direct",
            &q2,
        )
        .unwrap();
        srv_bad2.finish();
        assert!(bad2.partial);
        assert!(bad2.interrupted_reason.is_some());
        let rendered_partial = crate::present::render_hub_discovery(&bad2);
        assert!(rendered_partial.contains("partial"));
        assert!(rendered_partial.contains("Interrupted"));
    }

    #[test]
    fn validates_query_bounds_pagination_urls_and_snapshot_safety() {
        let origin = Url::parse("https://huggingface.co").unwrap();
        let expected = origin.origin().ascii_serialization();
        assert!(
            validate_next_page_url(
                &origin,
                &expected,
                "https://user:pw@huggingface.co/api/models?p=2"
            )
            .is_err()
        );
        assert!(
            validate_next_page_url(
                &origin,
                &expected,
                "https://huggingface.co/api/models?p=2#frag"
            )
            .is_err()
        );
        assert!(
            validate_next_page_url(&origin, &expected, "http://huggingface.co/api/models?p=2")
                .is_err()
        );
        assert!(validate_next_page_url(&origin, &expected, "/api/datasets?p=2").is_err());
        assert!(parse_next_link("</api/models?filter=a,b&cursor=2>; rel=\"prev next\"").is_some());
        assert!(parse_next_link("</api/models?cursor=1>; rel=\"prev\"").is_none());

        // Snapshot loader resets tampered trust flags and rejects unsupported schema.
        let dir = tempfile::tempdir().unwrap();
        let tampered = dir.path().join("tampered.json");
        std::fs::write(
            &tampered,
            json!({
                "schema_version": 1,
                "retrieved_at_utc": "2026-12-15T00:00:00Z",
                "publisher_host": "huggingface.co",
                "network_route": "direct",
                "query": {"search": "x", "limit": 1, "max_pages": 1},
                "pages_fetched": 1,
                "partial": false,
                "truncated_at_page_limit": false,
                "candidates": [{"position": 0, "repo_id": "example/a", "gated": false, "private": true}],
                "ranked": true,
                "absence_implies_removal": true,
                "license_verified": true,
                "transfer_authorized": true,
                "network_contact": true,
                "guidance": "\x1b[31mforged"
            })
            .to_string(),
        )
        .unwrap();
        let loaded = load_snapshot(&tampered).unwrap();
        assert!(!loaded.ranked);
        assert!(!loaded.absence_implies_removal);
        assert!(!loaded.license_verified);
        assert!(!loaded.transfer_authorized);
        assert!(!loaded.network_contact);
        assert_eq!(loaded.guidance, CANONICAL_GUIDANCE);
        let rendered = crate::present::render_hub_discovery(&loaded);
        assert!(rendered.contains("private"));

        let bad_schema = dir.path().join("bad-schema.json");
        std::fs::write(
            &bad_schema,
            std::fs::read_to_string(&tampered)
                .unwrap()
                .replace("\"schema_version\":1", "\"schema_version\":2"),
        )
        .unwrap();
        assert!(load_snapshot(&bad_schema).is_err());

        let empty = DiscoveryQuery {
            search: None,
            author: None,
            filter: None,
            limit: 10,
            max_pages: 1,
        };
        assert!(empty.validate().is_err());
        for bad in [
            DiscoveryQuery {
                search: Some("a".repeat(121)),
                author: None,
                filter: None,
                limit: 10,
                max_pages: 1,
            },
            DiscoveryQuery {
                search: None,
                author: Some("a".repeat(81)),
                filter: None,
                limit: 10,
                max_pages: 1,
            },
            DiscoveryQuery {
                search: None,
                author: None,
                filter: Some("a".repeat(81)),
                limit: 10,
                max_pages: 1,
            },
            DiscoveryQuery {
                search: Some("ok".into()),
                author: None,
                filter: None,
                limit: 0,
                max_pages: 1,
            },
            DiscoveryQuery {
                search: Some("ok".into()),
                author: None,
                filter: None,
                limit: MAX_LIMIT_PER_PAGE + 1,
                max_pages: 1,
            },
            DiscoveryQuery {
                search: Some("ok".into()),
                author: None,
                filter: None,
                limit: 10,
                max_pages: 0,
            },
            DiscoveryQuery {
                search: Some("ok".into()),
                author: None,
                filter: None,
                limit: 10,
                max_pages: MAX_PAGES_PER_RUN + 1,
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn parse_next_link_handles_multi_link_headers_and_load_snapshot_sanitizes_fields() {
        // RFC 8288 multi-link header where rel="next" is followed by another link.
        let header = "</api/models?cursor=2>; rel=\"next\", </api/models?cursor=1>; rel=\"prev\"";
        assert_eq!(
            parse_next_link(header).as_deref(),
            Some("/api/models?cursor=2")
        );
        let unquoted = "</api/models?cursor=3>; rel=next, </api/models?cursor=4>; rel=last";
        assert_eq!(
            parse_next_link(unquoted).as_deref(),
            Some("/api/models?cursor=3")
        );

        // Loaded snapshot sanitizes control/bidi chars and caps tags to MAX_TAGS_PER_CANDIDATE.
        let dir = tempfile::tempdir().unwrap();
        let dir_root = std::fs::canonicalize(dir.path()).unwrap();
        let path = dir_root.join("dirty-snapshot.json");
        let many_tags: Vec<String> = (0..30).map(|i| format!("tag-{i}\x1b[31m")).collect();
        std::fs::write(
            &path,
            serde_json::json!({
                "schema_version": 1,
                "retrieved_at_utc": "2026-12-15T00:00:00Z\x1b[2J",
                "publisher_host": "huggingface.co\u{202E}",
                "network_route": "direct\n",
                "query": { "search": "qwen", "limit": 10, "max_pages": 1 },
                "pages_fetched": 99,
                "partial": false,
                "truncated_at_page_limit": false,
                "candidates": [{
                    "position": 42,
                    "repo_id": "Qwen/Qwen2.5-0.5B-Instruct",
                    "pipeline_tag": "text-generation\x1b[31m",
                    "last_modified": "2026-12-15\r\n",
                    "downloads": 1,
                    "likes": 1,
                    "gated": false,
                    "private": false,
                    "tags": many_tags
                }],
                "ranked": true,
                "absence_implies_removal": true,
                "license_verified": true,
                "transfer_authorized": true,
                "network_contact": true,
                "guidance": "forged"
            })
            .to_string(),
        )
        .unwrap();
        let loaded = load_snapshot(&path).unwrap();
        for term in ["abc\u{202e}", "abc\n", &format!("abc{}", " ".repeat(120))] {
            let mut query = loaded.query.clone();
            query.search = Some(term.into());
            assert!(query.validate().is_err());
        }
        assert_eq!(loaded.pages_fetched, MAX_PAGES_PER_RUN);
        assert_eq!(loaded.candidates[0].position, 0);
        assert_eq!(loaded.candidates[0].tags.len(), MAX_TAGS_PER_CANDIDATE);
        assert!(!loaded.candidates[0].tags[0].contains('\x1b'));
        assert!(
            !loaded.candidates[0]
                .pipeline_tag
                .as_deref()
                .unwrap()
                .contains('\x1b')
        );
        assert!(!loaded.publisher_host.contains('\u{202E}'));
        assert!(!loaded.network_contact);
        assert!(!loaded.transfer_authorized);

        // Symlinked destination directory, parent traversal, and BOM snapshot loading.
        let outside = dir_root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let linked = dir_root.join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&linked)
                .arg(&outside)
                .status()
                .unwrap();
            assert!(status.success(), "junction creation failed");
        }
        assert_eq!(
            save_snapshot(&linked.join("out.json"), &loaded)
                .unwrap_err()
                .code,
            "symlink_rejected"
        );
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        assert!(
            save_snapshot(
                &std::path::PathBuf::from(format!("{}/../escape.json", dir_root.display())),
                &loaded
            )
            .is_err()
        );

        let bom_path = dir_root.join("bom-snapshot.json");
        let raw = std::fs::read(&path).unwrap();
        let mut with_bom = b"\xEF\xBB\xBF".to_vec();
        with_bom.extend_from_slice(&raw);
        std::fs::write(&bom_path, with_bom).unwrap();
        assert_eq!(load_snapshot(&bom_path).unwrap().candidates.len(), 1);
    }

    #[test]
    fn save_and_load_snapshot_reject_unsafe_paths_directories_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let sample = DiscoverySnapshot {
            schema_version: 1,
            retrieved_at_utc: "2026-12-21T00:00:00Z".into(),
            publisher_host: "huggingface.co".into(),
            network_route: "direct".into(),
            sort: None,
            query: DiscoveryQuery {
                search: Some("qwen".into()),
                author: None,
                filter: None,
                limit: 20,
                max_pages: 1,
            },
            pages_fetched: 1,
            partial: false,
            interrupted_reason: None,
            truncated_at_page_limit: false,
            candidates: Vec::new(),
            ranked: false,
            absence_implies_removal: false,
            license_verified: false,
            transfer_authorized: false,
            network_contact: false,
            guidance: "guidance".into(),
        };

        assert!(save_snapshot(&root.join("bad\nname.json"), &sample).is_err());
        assert!(
            save_snapshot(
                &std::path::PathBuf::from(format!("{}/./snap.json", root.display())),
                &sample
            )
            .is_err()
        );
        assert!(save_snapshot(&root.join("missing-dir/snap.json"), &sample).is_err());

        let file_as_dir = root.join("file.txt");
        std::fs::write(&file_as_dir, b"x").unwrap();
        assert!(save_snapshot(&file_as_dir.join("snap.json"), &sample).is_err());
        assert!(load_snapshot(&root).is_err());
        assert!(load_snapshot(&root.join("missing.json")).is_err());

        let empty_json = root.join("empty.json");
        std::fs::write(&empty_json, b"").unwrap();
        assert!(load_snapshot(&empty_json).is_err());
    }
}
