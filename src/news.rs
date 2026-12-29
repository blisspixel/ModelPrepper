//! Bounded manual model news feed reader and review inbox (#134, Wave 65).
//!
//! Reads user-supplied local feed files (JSON Feed 1.1, RSS 2.0, or Atom) offline with
//! strict byte and item ceilings. Treats all external text as untrusted data: strips
//! control and bidi characters, flags deceptive links, deduplicates repeated stories,
//! detects contradictory headlines and stale copies, and records per-source retrieval
//! outcomes. Kept strictly separate from `alerts`: a headline never establishes that a
//! model was removed, and no article can run tools, change a schedule, or approve a transfer.

use crate::{Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use url::{Host, Url};

/// Maximum accepted size of a single feed file (1 MiB).
pub const MAX_FEED_BYTES: usize = 1024 * 1024;

/// Maximum accepted items parsed from a single feed.
pub const MAX_ITEMS_PER_FEED: usize = 200;

/// Maximum number of feed files accepted in one manual pass.
pub const MAX_FEEDS: usize = 32;

const MAX_TITLE_CHARS: usize = 240;
const MAX_SUMMARY_CHARS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsSourceKind {
    PublisherAnnouncement,
    ReleaseFiles,
    IndependentReporting,
}

impl NewsSourceKind {
    fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("publisher_announcement") => Self::PublisherAnnouncement,
            Some("release_files") => Self::ReleaseFiles,
            _ => Self::IndependentReporting,
        }
    }
}

/// Publication age relative to the inbox reference day, independent of retrieval.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NewsFreshness {
    Unknown,
    Future,
    Stale,
    Recent,
}

impl NewsFreshness {
    fn classify(date: Option<&str>, ref_days: i64, stale_after_days: u32) -> Self {
        match date.and_then(parse_ymd_days) {
            None => Self::Unknown,
            Some(days) if days > ref_days => Self::Future,
            Some(days) if ref_days - days > i64::from(stale_after_days) => Self::Stale,
            Some(_) => Self::Recent,
        }
    }

    // A future or undated copy must never displace a usable publication date.
    fn priority(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Future => 1,
            Self::Stale => 2,
            Self::Recent => 3,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FeedOutcome {
    pub label: String,
    pub source_title: Option<String>,
    pub source_kind: NewsSourceKind,
    pub retrieval_outcome: &'static str,
    pub item_count: usize,
    pub stale: bool,
    pub freshness: NewsFreshness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NewsCitation {
    pub source: String,
    pub source_kind: NewsSourceKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_date: Option<String>,
    pub freshness: NewsFreshness,
    pub link: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NewsInboxItem {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub link: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject_repo: Option<String>,
    pub source_kind: NewsSourceKind,
    pub citations: Vec<NewsCitation>,
    pub repeated_count: usize,
    pub stale: bool,
    pub freshness: NewsFreshness,
    pub deceptive_link: bool,
    pub link_warnings: Vec<&'static str>,
    pub contradictory: bool,
    pub stance: &'static str,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NewsContradiction {
    pub subject: String,
    pub claim_sources: Vec<String>,
    pub note: &'static str,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NewsInboxReport {
    pub schema_version: u32,
    pub reference_date: String,
    pub stale_after_days: u32,
    pub feeds: Vec<FeedOutcome>,
    pub items: Vec<NewsInboxItem>,
    pub contradictions: Vec<NewsContradiction>,
    pub publisher_announcement_count: usize,
    pub release_files_count: usize,
    pub independent_reporting_count: usize,
    pub deduplicated_stories: usize,
    pub contradictory_stories: usize,
    pub deceptive_link_count: usize,
    pub stale_item_count: usize,
    pub unknown_date_item_count: usize,
    pub future_date_item_count: usize,
    pub feeds_without_recent_items: usize,
    pub unavailable_feed_count: usize,
    pub network_contact: bool,
    pub background_polling: bool,
    pub is_access_alert: bool,
    pub publisher_removal_established: bool,
    pub transfer_authorized: bool,
    pub can_run_tools: bool,
    pub schedule_mutated: bool,
    pub guidance: &'static str,
}

/// One user-supplied local feed input for offline evaluation.
pub struct FeedInput<'a> {
    pub label: String,
    pub bytes: Option<&'a [u8]>,
    pub unavailable_reason: Option<String>,
}

struct ParsedFeed {
    title: Option<String>,
    source_kind: NewsSourceKind,
    items: Vec<ParsedItem>,
}

struct ParsedItem {
    title: String,
    summary: Option<String>,
    link: String,
    published_date: Option<String>,
    modified_date: Option<String>,
}

/// Read local feed files (with strict 1 MiB cap per file) and evaluate them into a
/// deduplicated, untrusted-data review inbox.
pub fn read_feed_files(
    paths: &[std::path::PathBuf],
    stale_after_days: u32,
) -> Result<NewsInboxReport> {
    if paths.is_empty() || paths.len() > MAX_FEEDS {
        return Err(Error::new(
            "invalid_feed_count",
            format!("provide between 1 and {MAX_FEEDS} local feed files"),
        ));
    }
    let today = current_utc_date();
    let mut loaded: Vec<(String, Option<Vec<u8>>, Option<String>)> =
        Vec::with_capacity(paths.len());
    for path in paths {
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| sanitize_text(s, 80))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "feed".into());
        match read_bounded_feed(path) {
            Ok(bytes) => loaded.push((label, Some(bytes), None)),
            Err(reason) => loaded.push((label, None, Some(reason))),
        }
    }
    let inputs: Vec<FeedInput<'_>> = loaded
        .iter()
        .map(|(label, bytes, reason)| FeedInput {
            label: label.clone(),
            bytes: bytes.as_deref(),
            unavailable_reason: reason.clone(),
        })
        .collect();
    evaluate_feeds(&inputs, &today, stale_after_days)
}

fn read_bounded_feed(path: &Path) -> std::result::Result<Vec<u8>, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| "feed file unavailable".to_owned())?;
    if crate::vault::is_link_or_reparse(&meta) || !meta.is_file() {
        return Err("feed file must be a regular local file".to_owned());
    }
    let file = std::fs::File::open(path).map_err(|_| "feed file unavailable".to_owned())?;
    let mut bytes = Vec::new();
    file.take(MAX_FEED_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "feed file unreadable".to_owned())?;
    if bytes.len() > MAX_FEED_BYTES {
        return Err(format!("oversized: exceeds {MAX_FEED_BYTES} byte limit"));
    }
    Ok(bytes)
}

/// Evaluate in-memory feed payloads into a deduplicated review inbox relative to `reference_date`
/// (`YYYY-MM-DD`). Pure, offline, deterministic, and safe against hostile feed content.
pub fn evaluate_feeds(
    inputs: &[FeedInput<'_>],
    reference_date: &str,
    stale_after_days: u32,
) -> Result<NewsInboxReport> {
    if inputs.is_empty() || inputs.len() > MAX_FEEDS {
        return Err(Error::new(
            "invalid_feed_count",
            format!("provide between 1 and {MAX_FEEDS} feeds"),
        ));
    }
    let ref_days = parse_ymd_days(reference_date).ok_or_else(|| {
        Error::new(
            "invalid_reference_date",
            "reference_date must be YYYY-MM-DD",
        )
    })?;

    let mut feed_outcomes = Vec::with_capacity(inputs.len());
    let mut dedup: BTreeMap<String, NewsInboxItem> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut unavailable_feed_count = 0usize;

    for input in inputs {
        let label = sanitize_text(&input.label, 80);
        let Some(bytes) = input.bytes else {
            unavailable_feed_count += 1;
            let detail = input
                .unavailable_reason
                .as_deref()
                .map(|d| sanitize_text(d, 200));
            let outcome_kind = if detail
                .as_deref()
                .is_some_and(|d| d.starts_with("oversized:"))
            {
                "oversized"
            } else {
                "unavailable"
            };
            feed_outcomes.push(FeedOutcome {
                label,
                source_title: None,
                source_kind: NewsSourceKind::IndependentReporting,
                retrieval_outcome: outcome_kind,
                item_count: 0,
                stale: false,
                freshness: NewsFreshness::Unknown,
                detail,
            });
            continue;
        };
        if bytes.len() > MAX_FEED_BYTES {
            unavailable_feed_count += 1;
            feed_outcomes.push(FeedOutcome {
                label,
                source_title: None,
                source_kind: NewsSourceKind::IndependentReporting,
                retrieval_outcome: "oversized",
                item_count: 0,
                stale: false,
                freshness: NewsFreshness::Unknown,
                detail: Some(format!("exceeds {MAX_FEED_BYTES} byte limit")),
            });
            continue;
        }
        let parsed = match parse_feed_bytes(bytes) {
            Ok(feed) => feed,
            Err(reason) => {
                unavailable_feed_count += 1;
                feed_outcomes.push(FeedOutcome {
                    label,
                    source_title: None,
                    source_kind: NewsSourceKind::IndependentReporting,
                    retrieval_outcome: "malformed",
                    item_count: 0,
                    stale: false,
                    freshness: NewsFreshness::Unknown,
                    detail: Some(reason),
                });
                continue;
            }
        };

        let source_name = parsed.title.clone().unwrap_or_else(|| label.clone());
        let mut feed_freshness = NewsFreshness::Unknown;

        for raw_item in &parsed.items {
            let freshness = NewsFreshness::classify(
                raw_item.published_date.as_deref(),
                ref_days,
                stale_after_days,
            );
            if freshness.priority() > feed_freshness.priority() {
                feed_freshness = freshness;
            }
            let link_warnings = analyze_link(&raw_item.link);
            let deceptive_link = !link_warnings.is_empty();
            let dedup_key = story_dedup_key(&raw_item.title, &raw_item.link, deceptive_link);
            let stance = classify_stance(&raw_item.title, raw_item.summary.as_deref());
            let citation = NewsCitation {
                source: source_name.clone(),
                source_kind: parsed.source_kind,
                published_date: raw_item.published_date.clone(),
                modified_date: raw_item.modified_date.clone(),
                freshness,
                link: raw_item.link.clone(),
            };

            if let Some(existing) = dedup.get_mut(&dedup_key) {
                existing.repeated_count += 1;
                existing.citations.push(citation);
                // Canonical YYYY-MM-DD strings sort chronologically within each class.
                if (freshness.priority(), &raw_item.published_date)
                    > (existing.freshness.priority(), &existing.published_date)
                {
                    existing.freshness = freshness;
                    existing.stale = freshness == NewsFreshness::Stale;
                    existing.published_date = raw_item.published_date.clone();
                }
                if (existing.stance == "claims_removal_or_restriction"
                    && stance == "claims_available_or_active")
                    || (existing.stance == "claims_available_or_active"
                        && stance == "claims_removal_or_restriction")
                {
                    existing.contradictory = true;
                    existing.stance = "mixed_claim";
                }
                if matches!(parsed.source_kind, NewsSourceKind::PublisherAnnouncement)
                    || (matches!(parsed.source_kind, NewsSourceKind::ReleaseFiles)
                        && matches!(existing.source_kind, NewsSourceKind::IndependentReporting))
                {
                    existing.source_kind = parsed.source_kind;
                }
            } else {
                let subject_repo =
                    extract_repo_subject(&raw_item.title, raw_item.summary.as_deref());
                order.push(dedup_key.clone());
                dedup.insert(
                    dedup_key,
                    NewsInboxItem {
                        title: raw_item.title.clone(),
                        summary: raw_item.summary.clone(),
                        link: raw_item.link.clone(),
                        published_date: raw_item.published_date.clone(),
                        subject_repo,
                        source_kind: parsed.source_kind,
                        citations: vec![citation],
                        repeated_count: 1,
                        stale: freshness == NewsFreshness::Stale,
                        freshness,
                        deceptive_link,
                        link_warnings,
                        contradictory: false,
                        stance,
                    },
                );
            }
        }

        feed_outcomes.push(FeedOutcome {
            label,
            source_title: parsed.title,
            source_kind: parsed.source_kind,
            retrieval_outcome: "ok",
            item_count: parsed.items.len(),
            stale: feed_freshness == NewsFreshness::Stale,
            freshness: feed_freshness,
            detail: None,
        });
    }

    let mut items: Vec<NewsInboxItem> = order
        .into_iter()
        .filter_map(|key| dedup.remove(&key))
        .collect();

    // Detect contradictory stories about the same repository subject (case-insensitive).
    let mut stances_by_subject: BTreeMap<String, (String, BTreeSet<String>, BTreeSet<String>)> =
        BTreeMap::new();
    for item in &items {
        if let Some(subject) = &item.subject_repo {
            let key = subject.to_ascii_lowercase();
            let entry = stances_by_subject
                .entry(key)
                .or_insert_with(|| (subject.clone(), BTreeSet::new(), BTreeSet::new()));
            let sources: Vec<String> = item.citations.iter().map(|c| c.source.clone()).collect();
            match item.stance {
                "claims_removal_or_restriction" => entry.1.extend(sources),
                "claims_available_or_active" => entry.2.extend(sources),
                "mixed_claim" => {
                    entry.1.extend(sources.iter().cloned());
                    entry.2.extend(sources);
                }
                _ => {}
            }
        }
    }

    let mut contradictions = Vec::new();
    let mut conflicting_keys: BTreeSet<String> = BTreeSet::new();
    for (key, (display_subject, removal_sources, avail_sources)) in stances_by_subject {
        if !removal_sources.is_empty() && !avail_sources.is_empty() {
            conflicting_keys.insert(key);
            let mut claim_sources: Vec<String> =
                removal_sources.into_iter().chain(avail_sources).collect();
            claim_sources.sort();
            claim_sources.dedup();
            contradictions.push(NewsContradiction {
                subject: display_subject,
                claim_sources,
                note: "Conflicting articles report both removal/restriction and availability; verify directly with a fresh publisher review.",
            });
        }
    }
    for item in &mut items {
        if let Some(subject) = &item.subject_repo
            && conflicting_keys.contains(&subject.to_ascii_lowercase())
            && matches!(
                item.stance,
                "claims_removal_or_restriction" | "claims_available_or_active" | "mixed_claim"
            )
        {
            item.contradictory = true;
        }
    }

    let publisher_announcement_count = items
        .iter()
        .filter(|i| matches!(i.source_kind, NewsSourceKind::PublisherAnnouncement))
        .count();
    let release_files_count = items
        .iter()
        .filter(|i| matches!(i.source_kind, NewsSourceKind::ReleaseFiles))
        .count();
    let independent_reporting_count = items
        .iter()
        .filter(|i| matches!(i.source_kind, NewsSourceKind::IndependentReporting))
        .count();
    let deduplicated_stories = items.iter().filter(|i| i.repeated_count > 1).count();
    let contradictory_stories = items.iter().filter(|i| i.contradictory).count();
    let deceptive_link_count = items.iter().filter(|i| i.deceptive_link).count();
    let stale_item_count = items.iter().filter(|i| i.stale).count();
    let feeds_without_recent_items = feed_outcomes
        .iter()
        .filter(|feed| feed.freshness != NewsFreshness::Recent)
        .count();

    Ok(NewsInboxReport {
        schema_version: 1,
        reference_date: reference_date.to_owned(),
        stale_after_days,
        feeds: feed_outcomes,
        contradictions,
        publisher_announcement_count,
        release_files_count,
        independent_reporting_count,
        deduplicated_stories,
        contradictory_stories,
        deceptive_link_count,
        stale_item_count,
        unknown_date_item_count: items
            .iter()
            .filter(|i| i.freshness == NewsFreshness::Unknown)
            .count(),
        future_date_item_count: items
            .iter()
            .filter(|i| i.freshness == NewsFreshness::Future)
            .count(),
        feeds_without_recent_items,
        items,
        unavailable_feed_count,
        network_contact: false,
        background_polling: false,
        is_access_alert: false,
        publisher_removal_established: false,
        transfer_authorized: false,
        can_run_tools: false,
        schedule_mutated: false,
        guidance: "Untrusted review inbox only. Headlines never establish model removal or approve downloads; run an explicit publisher review and manual approval before any transfer.",
    })
}

fn parse_feed_bytes(bytes: &[u8]) -> std::result::Result<ParsedFeed, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "feed is not valid UTF-8".to_owned())?;
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("feed is empty".to_owned());
    }
    if trimmed.starts_with('{') {
        parse_json_feed(trimmed)
    } else if trimmed.starts_with('<') {
        parse_xml_feed(trimmed)
    } else {
        Err("unsupported feed format; expected JSON Feed 1.1, RSS 2.0, or Atom".to_owned())
    }
}

fn parse_json_feed(text: &str) -> std::result::Result<ParsedFeed, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON feed: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "JSON feed root must be an object".to_owned())?;
    let version = obj
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !version.starts_with("https://jsonfeed.org/version/") {
        return Err("missing or unsupported JSON Feed version".to_owned());
    }
    let title = obj
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(|s| sanitize_text(s, 120))
        .filter(|s| !s.is_empty());
    let source_kind = NewsSourceKind::parse(
        obj.get("_modelprepper_source_kind")
            .and_then(serde_json::Value::as_str),
    );
    let raw_items = obj
        .get("items")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "JSON feed missing items array".to_owned())?;
    if raw_items.len() > MAX_ITEMS_PER_FEED {
        return Err(format!("feed exceeds {MAX_ITEMS_PER_FEED} item limit"));
    }

    let mut items = Vec::with_capacity(raw_items.len());
    for entry in raw_items {
        let Some(map) = entry.as_object() else {
            continue;
        };
        let item_title = map
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(|s| sanitize_text(s, MAX_TITLE_CHARS))
            .unwrap_or_default();
        if item_title.is_empty() {
            continue;
        }
        let summary = map
            .get("summary")
            .or_else(|| map.get("content_text"))
            .and_then(serde_json::Value::as_str)
            .map(|s| sanitize_text(s, MAX_SUMMARY_CHARS))
            .filter(|s| !s.is_empty());
        let link = map
            .get("url")
            .or_else(|| map.get("external_url"))
            .and_then(serde_json::Value::as_str)
            .map(|s| sanitize_text(s, 512))
            .unwrap_or_default();
        let date = |key: &str| {
            map.get(key)
                .and_then(serde_json::Value::as_str)
                .and_then(extract_ymd)
        };
        items.push(ParsedItem {
            title: item_title,
            summary,
            link,
            published_date: date("date_published"),
            modified_date: date("date_modified"),
        });
    }
    Ok(ParsedFeed {
        title,
        source_kind,
        items,
    })
}

fn parse_xml_feed(text: &str) -> std::result::Result<ParsedFeed, String> {
    // Reject DTD/entity declarations up front (no XXE or entity expansion).
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err("XML DTD and entity declarations are refused".to_owned());
    }
    let rss_pos = find_open_tag(text, "rss").or_else(|| find_open_tag(text, "channel"));
    let atom_pos = find_open_tag(text, "feed");
    let is_atom = match (rss_pos, atom_pos) {
        (None, None) => return Err("XML document is neither RSS nor Atom".to_owned()),
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(r), Some(a)) => a < r,
    };

    let entry_tag = if is_atom { "entry" } else { "item" };
    let header_end = find_open_tag(text, entry_tag).unwrap_or(text.len());
    let feed_title = extract_tag_text(&text[..header_end], "title")
        .map(|s| sanitize_text(&s, 120))
        .filter(|s| !s.is_empty());

    let blocks = extract_blocks(text, entry_tag, MAX_ITEMS_PER_FEED + 1);
    if blocks.len() > MAX_ITEMS_PER_FEED {
        return Err(format!("feed exceeds {MAX_ITEMS_PER_FEED} item limit"));
    }

    let mut items = Vec::with_capacity(blocks.len());
    for block in blocks {
        let Some(raw_title) = extract_tag_text(block, "title") else {
            continue;
        };
        let title = sanitize_text(&raw_title, MAX_TITLE_CHARS);
        if title.is_empty() {
            continue;
        }
        let summary = extract_tag_text(block, "description")
            .or_else(|| extract_tag_text(block, "summary"))
            .map(|s| sanitize_text(&s, MAX_SUMMARY_CHARS))
            .filter(|s| !s.is_empty());
        let link = extract_tag_text(block, "link")
            .or_else(|| extract_atom_link_href(block))
            .map(|s| sanitize_text(&s, 512))
            .unwrap_or_default();
        let published_date = extract_tag_text(block, "pubDate")
            .or_else(|| extract_tag_text(block, "published"))
            .and_then(|s| extract_ymd(&s));
        items.push(ParsedItem {
            title,
            summary,
            link,
            published_date,
            modified_date: extract_tag_text(block, "updated").and_then(|s| extract_ymd(&s)),
        });
    }

    Ok(ParsedFeed {
        title: feed_title,
        source_kind: NewsSourceKind::IndependentReporting,
        items,
    })
}

fn find_open_tag(text: &str, tag: &str) -> Option<usize> {
    let needle = format!("<{tag}");
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find(&needle) {
        let pos = cursor + rel;
        let after = &text[pos + needle.len()..];
        if let Some(ch) = after.chars().next()
            && (ch == '>' || ch == '/' || ch.is_ascii_whitespace())
        {
            return Some(pos);
        }
        cursor = pos + needle.len();
    }
    None
}

fn extract_blocks<'a>(text: &'a str, tag: &str, max: usize) -> Vec<&'a str> {
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while out.len() < max {
        let Some(rel_start) = find_open_tag(&text[cursor..], tag) else {
            break;
        };
        let start = cursor + rel_start;
        let Some(rel_gt) = text[start..].find('>') else {
            break;
        };
        let tag_end = start + rel_gt;
        if text.as_bytes().get(tag_end.saturating_sub(1)) == Some(&b'/') {
            cursor = tag_end + 1;
            continue;
        }
        let body_start = tag_end + 1;
        let Some(rel_end) = text[body_start..].find(&close) else {
            break;
        };
        out.push(&text[body_start..body_start + rel_end]);
        cursor = body_start + rel_end + close.len();
    }
    out
}

fn extract_tag_text(block: &str, tag: &str) -> Option<String> {
    let close = format!("</{tag}>");
    let mut cursor = 0usize;
    while let Some(rel_start) = find_open_tag(&block[cursor..], tag) {
        let start = cursor + rel_start;
        let gt_rel = block[start..].find('>')?;
        let tag_end = start + gt_rel;
        if block.as_bytes().get(tag_end.saturating_sub(1)) == Some(&b'/') {
            cursor = tag_end + 1;
            continue;
        }
        let body = &block[tag_end + 1..];
        let trimmed_body = body.trim_start();
        if let Some(cdata_rest) = trimmed_body.strip_prefix("<![CDATA[")
            && let Some(cdata_end) = cdata_rest.find("]]>")
        {
            return Some(cdata_rest[..cdata_end].trim().to_owned());
        }
        let end = body.find(&close)?;
        return Some(decode_xml_entities(body[..end].trim()));
    }
    None
}

fn extract_atom_link_href(block: &str) -> Option<String> {
    let mut cursor = 0usize;
    while let Some(rel_start) = find_open_tag(&block[cursor..], "link") {
        let start = cursor + rel_start;
        let end_rel = block[start..].find('>')?;
        let tag = &block[start..start + end_rel];
        cursor = start + end_rel + 1;
        if let Some(href) = extract_attr(tag, "href") {
            return Some(decode_xml_entities(&href));
        }
    }
    None
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let mut cursor = 0usize;
    while let Some(rel) = tag[cursor..].find(&needle) {
        let pos = cursor + rel;
        let boundary_ok = pos == 0
            || tag[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_whitespace());
        cursor = pos + needle.len();
        if !boundary_ok {
            continue;
        }
        let after = &tag[cursor..];
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let inner = &after[1..];
        let close = inner.find(quote)?;
        return Some(inner[..close].to_owned());
    }
    None
}

/// Decode standard XML named entities in a single safe order (`&amp;` last to prevent double-decoding).
fn decode_xml_entities(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Analyze a feed item link for deceptive or unsafe patterns without contacting any host.
pub fn analyze_link(raw: &str) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        warnings.push("missing_url");
        return warnings;
    }
    let Ok(url) = Url::parse(trimmed) else {
        warnings.push("invalid_url");
        return warnings;
    };
    if url.scheme() != "https" {
        warnings.push("non_https_scheme");
    }
    if !url.username().is_empty() || url.password().is_some() {
        warnings.push("embedded_credentials");
    }
    match url.host() {
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => warnings.push("ip_literal_host"),
        Some(Host::Domain(domain)) => {
            if domain
                .to_ascii_lowercase()
                .split('.')
                .any(|label| label.starts_with("xn--"))
            {
                warnings.push("punycode_host");
            }
        }
        None => warnings.push("missing_host"),
    }
    warnings
}

fn story_dedup_key(title: &str, link: &str, deceptive_link: bool) -> String {
    if !deceptive_link
        && let Ok(url) = Url::parse(link.trim())
        && url.scheme() == "https"
        && let Some(host) = url.host_str()
    {
        let clean_host = host.to_ascii_lowercase();
        let port = url.port().map_or(String::new(), |p| format!(":{p}"));
        let path = url.path().trim_end_matches('/');
        let mut kept_query: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| {
                let kl = k.to_ascii_lowercase();
                !kl.starts_with("utm_") && kl != "ref" && kl != "fbclid"
            })
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        kept_query.sort();
        let query_suffix = if kept_query.is_empty() {
            String::new()
        } else {
            // A decoded '&' inside a value must not turn into a second parameter.
            let joined = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(kept_query)
                .finish();
            format!("?{joined}")
        };
        return format!("url:{clean_host}{port}{path}{query_suffix}");
    }
    let norm_title: String = title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!("title:{norm_title}")
}

fn extract_repo_subject(title: &str, summary: Option<&str>) -> Option<String> {
    let combined = match summary {
        Some(s) => format!("{title} {s}"),
        None => title.to_owned(),
    };
    for raw_tok in combined.split_whitespace() {
        let tok = raw_tok.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')' | '[' | ']' | ',' | '.' | ':' | ';' | '"' | '\''
            )
        });
        let lower = tok.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "and/or" | "cpu/gpu" | "gpu/cpu" | "http/https"
        ) {
            continue;
        }
        if let Some((owner, name)) = tok.split_once('/')
            && owner.len() >= 2
            && name.len() >= 3
            && !name.contains('/')
            && !owner.contains(':')
            && owner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && owner.chars().any(|c| c.is_ascii_alphabetic())
            && name.chars().any(|c| c.is_ascii_alphabetic())
        {
            return Some(format!("{owner}/{name}"));
        }
    }
    None
}

fn has_word(haystack: &str, word: &str) -> bool {
    let mut cursor = 0usize;
    while let Some(rel) = haystack[cursor..].find(word) {
        let start = cursor + rel;
        let end = start + word.len();
        let before_ok = start == 0
            || !haystack[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        cursor = start + 1;
    }
    false
}

fn classify_stance(title: &str, summary: Option<&str>) -> &'static str {
    let lower = match summary {
        Some(s) => format!("{} {}", title.to_ascii_lowercase(), s.to_ascii_lowercase()),
        None => title.to_ascii_lowercase(),
    };
    // A hosted endpoint sunset alone says nothing about published weight access.
    if ["api", "endpoint", "hosted service"]
        .iter()
        .any(|word| has_word(&lower, word))
        && [
            "deprecated",
            "sunset",
            "retired",
            "discontinued",
            "shutting down",
            "shutdown",
            "removed",
        ]
        .iter()
        .any(|word| has_word(&lower, word))
        && (![
            "weights",
            "weight",
            "checkpoint",
            "download",
            "gguf",
            "safetensors",
        ]
        .iter()
        .any(|word| has_word(&lower, word))
            || [
                "weights unchanged",
                "weights are unchanged",
                "weights remain public",
                "weights remain available",
            ]
            .iter()
            .any(|word| has_word(&lower, word)))
    {
        return "service_notice";
    }
    let removal = [
        "removed",
        "deleted",
        "taken down",
        "takedown",
        "deprecated",
        "revoked",
        "pulled",
        "gated",
        "unavailable",
    ]
    .iter()
    .any(|kw| has_word(&lower, kw));
    let available = [
        "available",
        "restored",
        "remains public",
        "still live",
        "re-uploaded",
        "released",
    ]
    .iter()
    .any(|kw| has_word(&lower, kw));
    match (removal, available) {
        (true, false) => "claims_removal_or_restriction",
        (false, true) => "claims_available_or_active",
        (true, true) => "mixed_claim",
        (false, false) => "informational",
    }
}

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut prev_space = true;
    for ch in raw.chars() {
        if is_hostile_control(ch) {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && count < max_chars {
                out.push(' ');
                count += 1;
                prev_space = true;
            }
            continue;
        }
        if count >= max_chars {
            break;
        }
        out.push(ch);
        count += 1;
        prev_space = false;
    }
    out.trim_end().to_owned()
}

fn is_hostile_control(ch: char) -> bool {
    (ch.is_control() && !matches!(ch, ' ' | '\t' | '\n' | '\r'))
        || matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// Extract a canonical `YYYY-MM-DD` date from ISO-8601 (`2026-12-14...`) or RSS 2.0 RFC-2822
/// (`Mon, 14 Dec 2026 10:00:00 GMT`) strings without panicking on multi-byte UTF-8.
fn extract_ymd(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(prefix) = trimmed.get(..10)
        && parse_ymd_days(prefix).is_some()
    {
        return Some(prefix.to_owned());
    }
    parse_rfc2822_ymd(trimmed)
}

fn parse_rfc2822_ymd(raw: &str) -> Option<String> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    for window in tokens.windows(3) {
        let day_str = window[0];
        let mon_str = window[1];
        let year_str = window[2];
        if (1..=2).contains(&day_str.len())
            && day_str.bytes().all(|b| b.is_ascii_digit())
            && year_str.len() == 4
            && year_str.bytes().all(|b| b.is_ascii_digit())
        {
            let month = match mon_str.to_ascii_lowercase().as_str() {
                "jan" => 1,
                "feb" => 2,
                "mar" => 3,
                "apr" => 4,
                "may" => 5,
                "jun" => 6,
                "jul" => 7,
                "aug" => 8,
                "sep" => 9,
                "oct" => 10,
                "nov" => 11,
                "dec" => 12,
                _ => continue,
            };
            let day: u32 = day_str.parse().ok()?;
            let candidate = format!("{year_str}-{month:02}-{day:02}");
            if parse_ymd_days(&candidate).is_some() {
                return Some(candidate);
            }
        }
    }
    None
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

pub(crate) fn parse_ymd_days(ymd: &str) -> Option<i64> {
    let bytes = ymd.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let y: i64 = ymd[0..4].parse().ok()?;
    let m: i64 = ymd[5..7].parse().ok()?;
    let d: i64 = ymd[8..10].parse().ok()?;
    let max_d = days_in_month(y, m);
    if max_d == 0 || d < 1 || d > max_d {
        return None;
    }
    // Howard Hinnant civil-from-days formula (UTC proleptic Gregorian).
    let y_adj = y - i64::from(m <= 2);
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let m_adj = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * m_adj + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn current_utc_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = secs.div_euclid(86_400);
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
    format!("{year:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn date_gaps_are_visible_even_if_no_story_is_stale() {
        let digest = json!({
            "version": "https://jsonfeed.org/version/1.1",
            "items": [
                {"title": "Edited only", "date_modified": "2026-12-15"},
                {"title": "Impossible", "date_published": "2026-02-29"},
                {"title": "Scheduled", "date_published": "2026-12-16"}
            ]
        })
        .to_string();
        let inputs = [
            FeedInput { label: "digest".into(), bytes: Some(digest.as_bytes()), unavailable_reason: None },
            FeedInput {
                label: "updates".into(),
                bytes: Some(b"<feed><entry><title>Revised only</title><updated>2026-12-15T00:00:00Z</updated></entry></feed>"),
                unavailable_reason: None,
            },
            FeedInput { label: "empty".into(), bytes: Some(b"<rss><channel></channel></rss>"), unavailable_reason: None },
            FeedInput { label: "missing".into(), bytes: None, unavailable_reason: None },
            FeedInput {
                label: "recent".into(),
                bytes: Some(b"<rss><channel><item><title>Threshold</title><pubDate>Sun, 15 Nov 2026 00:00:00 GMT</pubDate></item></channel></rss>"),
                unavailable_reason: None,
            },
        ];
        let report = evaluate_feeds(&inputs, "2026-12-15", 30).unwrap();
        assert_eq!(report.stale_item_count, 0);
        assert_eq!(report.unknown_date_item_count, 3);
        assert_eq!(report.future_date_item_count, 1);
        assert_eq!(report.feeds_without_recent_items, 4);
        assert_eq!(report.unavailable_feed_count, 1);
        assert_eq!(report.feeds[0].freshness, NewsFreshness::Future);
        assert_eq!(report.feeds[1].freshness, NewsFreshness::Unknown);
        assert_eq!(report.feeds[4].freshness, NewsFreshness::Recent);
        for index in [0, 3] {
            assert!(report.items[index].published_date.is_none());
            assert_eq!(
                report.items[index].citations[0].modified_date.as_deref(),
                Some("2026-12-15")
            );
        }
        assert!(!report.publisher_removal_established);
        assert!(!report.transfer_authorized);
    }

    #[test]
    fn duplicate_dates_use_latest_nonfuture_publication_in_either_order() {
        for (latest, expected) in [
            ("2026-11-14", NewsFreshness::Stale),
            ("2026-12-15", NewsFreshness::Recent),
        ] {
            let mut dates = [Some("2026-10-01"), Some(latest), None, Some("2099-01-01")];
            for _ in 0..2 {
                let feed = json!({
                    "version": "https://jsonfeed.org/version/1.1",
                    "items": dates.map(|date| json!({
                        "title": "Repeated", "url": "https://example.org/story",
                        "date_published": date
                    }))
                })
                .to_string();
                let input = FeedInput {
                    label: "news".into(),
                    bytes: Some(feed.as_bytes()),
                    unavailable_reason: None,
                };
                let report = evaluate_feeds(&[input], "2026-12-15", 30).unwrap();
                assert_eq!(report.items.len(), 1);
                let item = &report.items[0];
                assert_eq!(item.published_date.as_deref(), Some(latest));
                assert_eq!(item.freshness, expected);
                assert_eq!(item.stale, expected == NewsFreshness::Stale);
                assert_eq!(report.feeds[0].freshness, expected);
                assert_eq!(report.feeds[0].stale, item.stale);
                assert_eq!(report.feeds_without_recent_items, usize::from(item.stale));
                assert_eq!(report.future_date_item_count, 0);
                assert_eq!(report.unknown_date_item_count, 0);
                assert!(
                    item.citations
                        .iter()
                        .any(|c| c.freshness == NewsFreshness::Future)
                );
                assert!(
                    item.citations
                        .iter()
                        .any(|c| c.freshness == NewsFreshness::Unknown)
                );
                dates.reverse();
            }
        }
    }

    #[test]
    fn evaluates_contradictions_duplicates_stale_deceptive_and_unavailable_feeds() {
        let publisher_feed = json!({
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Publisher Announcements",
            "_modelprepper_source_kind": "publisher_announcement",
            "items": [
                {
                    "title": "Qwen/Qwen2.5-3B-Instruct remains public and available",
                    "url": "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct?utm_source=feed",
                    "date_published": "2026-12-14T10:00:00Z"
                },
                {
                    "title": "Old release notice",
                    "url": "https://huggingface.co/example/old-model",
                    "date_published": "2026-09-01T00:00:00Z"
                }
            ]
        })
        .to_string();

        let independent_rss = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0"><channel>
          <title>Community &amp;lt;Watch&amp;gt;</title>
          <item/>
          <item2><title>ignored</title></item2>
          <item>
            <title>Rumor: qwen/qwen2.5-3b-instruct removed from mirror</title>
            <description><![CDATA[and/or mirror rumor for Qwen/Qwen2.5-3B-Instruct]]></description>
            <link>https://huggingface.co@evil.example/phish</link>
            <pubDate>Sun, 13 Dec 2026 10:00:00 GMT</pubDate>
          </item>
          <item>
            <title>Qwen/Qwen2.5-3B-Instruct remains public and available (repost)</title>
            <link>https://huggingface.co/Qwen/Qwen2.5-3B-Instruct/</link>
            <pubDate>Mon, 14 Dec 2026 10:00:00 GMT</pubDate>
          </item>
        </channel></rss>"#;

        let atom_feed = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <title>Atom Release Feed</title>
          <entry>
            <title>Phishing link test {}spoof</title>
            <link data-href="https://ignored.example" href="http://127.0.0.1/model" />
            <updated>2026年12月15日</updated>
          </entry>
        </feed>"#,
            "\u{202E}\u{2029}\u{2028}\x1b"
        );

        let inputs = [
            FeedInput {
                label: "publisher.json".into(),
                bytes: Some(publisher_feed.as_bytes()),
                unavailable_reason: None,
            },
            FeedInput {
                label: "community.rss".into(),
                bytes: Some(independent_rss.as_bytes()),
                unavailable_reason: None,
            },
            FeedInput {
                label: "atom.xml".into(),
                bytes: Some(atom_feed.as_bytes()),
                unavailable_reason: None,
            },
            FeedInput {
                label: "offline.json".into(),
                bytes: None,
                unavailable_reason: Some("feed file unavailable".into()),
            },
            FeedInput {
                label: "xxe.xml".into(),
                bytes: Some(b"<!DOCTYPE foo [<!ENTITY xxe 'bad'>]><rss><channel></channel></rss>"),
                unavailable_reason: None,
            },
        ];

        let report = evaluate_feeds(&inputs, "2026-12-15", 30).unwrap();
        assert!(!report.network_contact);
        assert!(!report.background_polling);
        assert!(!report.is_access_alert);
        assert!(!report.publisher_removal_established);
        assert!(!report.transfer_authorized);
        assert!(!report.can_run_tools);
        assert!(!report.schedule_mutated);

        assert_eq!(report.unavailable_feed_count, 2);
        assert_eq!(report.deduplicated_stories, 1);
        assert_eq!(report.contradictions.len(), 1);
        assert_eq!(report.contradictions[0].subject, "Qwen/Qwen2.5-3B-Instruct");
        assert_eq!(report.contradictory_stories, 2);
        assert_eq!(report.deceptive_link_count, 2);
        assert_eq!(report.stale_item_count, 1);
        assert_eq!(report.publisher_announcement_count, 2);
        assert_eq!(report.independent_reporting_count, 2);
        // No double-decoding of &amp;lt; -> must stay literal "&lt;".
        assert_eq!(
            report.feeds[1].source_title.as_deref(),
            Some("Community &lt;Watch&gt;")
        );
        // Bidi/separator/control chars stripped from Atom title, and multi-byte date did not panic.
        let atom_item = report.items.last().unwrap();
        assert_eq!(atom_item.title, "Phishing link test spoof");
        assert!(atom_item.published_date.is_none());

        // Word-boundary stance checks: "unavailable" != "available", "ungated" != "gated".
        assert_eq!(
            classify_stance("Model is unavailable", None),
            "claims_removal_or_restriction"
        );
        assert_eq!(
            classify_stance("Model is ungated and investigated", None),
            "informational"
        );
        assert_eq!(
            classify_stance("Model removed then restored", None),
            "mixed_claim"
        );

        // Date validation rejects impossible calendar dates and signed numbers.
        assert!(parse_ymd_days("2026-02-29").is_none());
        assert!(parse_ymd_days("2024-02-29").is_some());
        assert!(parse_ymd_days("+026-+1-+1").is_none());

        // Link analysis checks.
        assert!(analyze_link("https://xn--hggingface-9db.co/m").contains(&"punycode_host"));
        assert!(analyze_link("javascript:alert(1)").contains(&"non_https_scheme"));
        assert!(analyze_link("").contains(&"missing_url"));
        assert!(analyze_link("not a url").contains(&"invalid_url"));

        let rendered = crate::present::render_news_inbox(&report);
        assert!(rendered.contains("Model news inbox"));
        assert!(rendered.contains("Contradictions"));
    }

    #[test]
    fn refuses_empty_oversized_or_malformed_feeds_and_reads_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let valid_path = dir.path().join("feed.json");
        std::fs::write(
            &valid_path,
            json!({
                "version": "https://jsonfeed.org/version/1.1",
                "title": "Release Files",
                "_modelprepper_source_kind": "release_files",
                "items": [{
                    "title": "example/model released",
                    "url": "https://huggingface.co/example/model?id=1",
                    "date_published": "2026-12-15"
                }]
            })
            .to_string(),
        )
        .unwrap();
        let missing_path = dir.path().join("missing.json");

        let report = read_feed_files(&[valid_path, missing_path], 30).unwrap();
        assert_eq!(report.release_files_count, 1);
        assert_eq!(report.unavailable_feed_count, 1);
        assert!(read_feed_files(&[], 30).is_err());
        assert!(
            evaluate_feeds(
                &[FeedInput {
                    label: "a".into(),
                    bytes: Some(b"{}"),
                    unavailable_reason: None,
                }],
                "bad-date",
                30,
            )
            .is_err()
        );

        // Malformed / empty / non-UTF8 / oversized feeds are reported without panicking.
        let oversized = vec![b' '; MAX_FEED_BYTES + 1];
        let bad_inputs = [
            FeedInput {
                label: "huge.json".into(),
                bytes: Some(&oversized),
                unavailable_reason: None,
            },
            FeedInput {
                label: "empty.txt".into(),
                bytes: Some(b"   "),
                unavailable_reason: None,
            },
            FeedInput {
                label: "bin.dat".into(),
                bytes: Some(&[0xff, 0xfe]),
                unavailable_reason: None,
            },
            FeedInput {
                label: "plain.txt".into(),
                bytes: Some(b"hello world"),
                unavailable_reason: None,
            },
            FeedInput {
                label: "bad.xml".into(),
                bytes: Some(b"<html/>"),
                unavailable_reason: None,
            },
            FeedInput {
                label: "bad.json".into(),
                bytes: Some(b"{\"version\":\"bad\"}"),
                unavailable_reason: None,
            },
        ];
        let bad_report = evaluate_feeds(&bad_inputs, "2026-12-15", 30).unwrap();
        assert_eq!(bad_report.unavailable_feed_count, 6);
        assert_eq!(bad_report.feeds[0].retrieval_outcome, "oversized");
        assert_eq!(bad_report.feeds[1].retrieval_outcome, "malformed");
    }

    #[test]
    fn encoded_delimiter_is_not_a_second_parameter() {
        assert_ne!(
            story_dedup_key("", "https://example.org/a?k=x%26z%3Dy", false),
            story_dedup_key("", "https://example.org/a?k=x&z=y", false)
        );
        assert_ne!(
            classify_stance("Hosted API deprecated and weights removed", None),
            "service_notice"
        );
    }

    #[test]
    fn covers_dedup_upgrades_limits_and_rfc2822_months() {
        // Empty input slice rejected.
        assert!(evaluate_feeds(&[], "2026-12-15", 30).is_err());

        // Oversized file on disk returns retrieval_outcome = "oversized".
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("huge.json");
        std::fs::write(&big, vec![b' '; MAX_FEED_BYTES + 1]).unwrap();
        let disk_over = read_feed_files(&[big], 30).unwrap();
        assert_eq!(disk_over.feeds[0].retrieval_outcome, "oversized");

        // Duplicate merging: stale -> fresh date update, conflicting stance on same URL,
        // and source_kind upgrade independent -> release_files -> publisher_announcement.
        let stale_ind = json!({
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Blog A",
            "items": [
                "not-an-object",
                {"title": "   ", "url": "https://example.org/blank"},
                {
                    "title": "example/alpha removed",
                    "url": "https://example.org/story?id=7",
                    "date_published": "2026-01-01"
                }
            ]
        })
        .to_string();
        let fresh_rel = json!({
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Release Mirror",
            "_modelprepper_source_kind": "release_files",
            "items": [{
                "title": "example/alpha restored and available",
                "url": "https://example.org/story?id=7&utm_medium=rss",
                "date_published": "2026-12-14"
            }]
        })
        .to_string();
        let pub_dup = json!({
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Official",
            "_modelprepper_source_kind": "publisher_announcement",
            "items": [{
                "title": "example/alpha official note",
                "url": "https://example.org/story?id=7",
                "date_published": "2026-12-15"
            }]
        })
        .to_string();
        let rep = evaluate_feeds(
            &[
                FeedInput {
                    label: "a.json".into(),
                    bytes: Some(stale_ind.as_bytes()),
                    unavailable_reason: None,
                },
                FeedInput {
                    label: "b.json".into(),
                    bytes: Some(fresh_rel.as_bytes()),
                    unavailable_reason: None,
                },
                FeedInput {
                    label: "c.json".into(),
                    bytes: Some(pub_dup.as_bytes()),
                    unavailable_reason: None,
                },
            ],
            "2026-12-15",
            30,
        )
        .unwrap();
        assert_eq!(rep.items.len(), 1);
        assert_eq!(rep.items[0].repeated_count, 3);
        assert!(!rep.items[0].stale);
        assert_eq!(rep.items[0].published_date.as_deref(), Some("2026-12-15"));
        assert!(rep.items[0].contradictory);
        assert_eq!(rep.items[0].stance, "mixed_claim");
        assert_eq!(
            rep.items[0].source_kind,
            NewsSourceKind::PublisherAnnouncement
        );

        // Exceeding MAX_ITEMS_PER_FEED is refused as malformed.
        let many: Vec<_> = (0..=MAX_ITEMS_PER_FEED)
            .map(|i| json!({"title": format!("item {i}"), "url": format!("https://example.org/{i}")}))
            .collect();
        let too_many_json = json!({
            "version": "https://jsonfeed.org/version/1.1",
            "items": many
        })
        .to_string();
        let too_many = evaluate_feeds(
            &[FeedInput {
                label: "many.json".into(),
                bytes: Some(too_many_json.as_bytes()),
                unavailable_reason: None,
            }],
            "2026-12-15",
            30,
        )
        .unwrap();
        assert_eq!(too_many.feeds[0].retrieval_outcome, "malformed");

        // All 12 RFC-2822 months parse cleanly; invalid month/day returns None.
        for (mon, expected) in [
            ("Jan", "2026-01-05"),
            ("Feb", "2026-02-05"),
            ("Mar", "2026-03-05"),
            ("Apr", "2026-04-05"),
            ("May", "2026-05-05"),
            ("Jun", "2026-06-05"),
            ("Jul", "2026-07-05"),
            ("Aug", "2026-08-05"),
            ("Sep", "2026-09-05"),
            ("Oct", "2026-10-05"),
            ("Nov", "2026-11-05"),
            ("Dec", "2026-12-05"),
        ] {
            assert_eq!(
                extract_ymd(&format!("Mon, 5 {mon} 2026 00:00:00 GMT")).as_deref(),
                Some(expected)
            );
        }
        assert!(extract_ymd("Mon, 31 Feb 2026 00:00:00 GMT").is_none());
        assert!(extract_ymd("Mon, 5 Foo 2026 00:00:00 GMT").is_none());

        // Self-closing tag before real tag & Atom preceding <rss> mention.
        let tricky_atom = r#"<feed><title/><title>Atom &lt;rss&gt;</title><entry><title>Item</title><link rel="self"/><link href='https://example.org/x'/></entry></feed>"#;
        let parsed = parse_xml_feed(tricky_atom).unwrap();
        assert_eq!(parsed.title.as_deref(), Some("Atom <rss>"));
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].link, "https://example.org/x");
    }

    #[test]
    fn xml_dtd_dedup_keys_and_repo_subjects_handle_tricky_inputs() {
        assert!(parse_xml_feed("<!DOCTYPE foo><rss/>").is_err());
        assert!(parse_xml_feed("<!ENTITY x 'y'><feed/>").is_err());
        assert!(parse_xml_feed("<note><title>x</title></note>").is_err());

        let too_many_items = format!(
            "<rss><channel>{}</channel></rss>",
            "<item><title>x</title></item>".repeat(MAX_ITEMS_PER_FEED + 1)
        );
        assert!(parse_xml_feed(&too_many_items).is_err());

        // RSS with <title/> empty skipped and valid item parsed cleanly.
        let rss = r#"<rss><channel><title>Feed</title><item><title/><summary/></item><item foo="1"><title>Ok</title><link>https://example.org/p</link></item></channel></rss>"#;
        let parsed_rss = parse_xml_feed(rss).unwrap();
        assert_eq!(parsed_rss.items.len(), 1);

        // Dedup key normalizes HTTPS query params, strips utm/ref/fbclid, and falls back to title on deceptive links.
        assert_eq!(
            story_dedup_key(
                "Some Title!",
                "https://Example.COM:8443/path/?utm_source=x&ref=y&fbclid=z&k=a%26b",
                false
            ),
            "url:example.com:8443/path?k=a%26b"
        );
        assert_eq!(
            story_dedup_key("Hello, World!!", "https://example.org/a", true),
            "title:hello world"
        );
        assert_eq!(
            extract_repo_subject("Compare cpu/gpu with (Qwen/Qwen2.5-0.5B-Instruct).", None)
                .as_deref(),
            Some("Qwen/Qwen2.5-0.5B-Instruct")
        );
        assert_eq!(extract_repo_subject("use and/or only", None), None);
        assert!(has_word("qwen model removed!", "removed"));
        assert!(!has_word("unremoved", "removed"));
    }
}
