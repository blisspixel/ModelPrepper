//! Public, file-specific access observations. No vault, model runtime or feed URL is opened.
use crate::{Error, Result, http::Http, news, validation};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    repo: String,
    revision: String,
    file: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub(crate) enum Access {
    Linked { sha256: String, size_bytes: u64 },
    Gated,
    EntryMissing,
    RevisionMissing,
    Unknown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    observed_unix: i64,
    pub(crate) observed_utc: String,
    http_status: u16,
    pub(crate) access: Access,
}

fn invalid() -> Error {
    Error::new(
        "invalid_scout_report",
        "Use an earlier conclusive live scout report for this exact repository, commit and weight file.",
    )
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

// Read only original observations. A replay cannot be promoted to a fresh publisher check.
#[derive(Deserialize)]
struct Saved {
    schema_version: u32,
    #[serde(deserialize_with = "object")]
    target: Target,
    source_url: String,
    mode: String,
    #[serde(deserialize_with = "object")]
    observation: Observation,
}

// The derived struct decoder also accepts positional arrays. Require named fields.
fn object<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a scout report object")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    deserializer.deserialize_map(Object(std::marker::PhantomData))
}

impl Saved {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut json = serde_json::Deserializer::from_slice(bytes);
        let saved = object(&mut json).map_err(|_| invalid())?;
        json.end().map_err(|_| invalid())?;
        Ok(saved)
    }
}

/// Bind a single, bounded report to the expected candidate before joining by path.
pub(crate) fn candidate_observation(
    path: &Path,
    repo: &str,
    revision: &str,
) -> Result<(String, Observation)> {
    use std::{fs, io::Read};
    const CAP: u64 = 64 * 1024;
    let unreadable = |_| Error::new("filesystem_unreadable", "cannot read scout report");
    let meta = fs::symlink_metadata(path).map_err(unreadable)?;
    if crate::vault::is_link_or_reparse(&meta) {
        return Err(Error::new("symlink_rejected", "linked scout report"));
    }
    if !meta.is_file() {
        return Err(Error::new(
            "filesystem_unreadable",
            "expected a regular scout file",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(unreadable)?
        .take(CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > CAP {
        return Err(Error::new("file_too_large", "scout report exceeds 64 KiB"));
    }
    let saved = Saved::parse(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
    let target =
        Target::new(repo, revision.to_owned(), saved.target.file.clone()).map_err(|_| invalid())?;
    let observation = target.validate(saved)?;
    Ok((target.file, observation))
}

impl Target {
    pub(crate) fn new(repo: &str, revision: String, file: String) -> Result<Self> {
        let repo = validation::normalize_repo(repo)?;
        validation::validate_hex(&revision, 40)?;
        validation::validate_file_path(&file)?;
        if !Self::supports(&file) {
            return Err(Error::new(
                "invalid_weight_file",
                "Choose one .gguf or .safetensors file.",
            ));
        }
        Ok(Self {
            repo,
            revision,
            file,
        })
    }

    pub(crate) fn supports(file: &str) -> bool {
        matches!(
            file.rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .as_deref(),
            Some("gguf" | "safetensors")
        )
    }

    fn url(&self) -> Url {
        let mut url = Url::parse("https://huggingface.co").expect("fixed Hub origin");
        url.path_segments_mut()
            .expect("hierarchical Hub URL")
            .extend(self.repo.split('/'))
            .extend(["resolve", &self.revision])
            .extend(self.file.split('/'));
        url
    }

    fn load(&self, path: &Path) -> Result<Observation> {
        self.validate(Saved::parse(crate::cli::read_text(path)?.as_bytes())?)
    }

    fn validate(&self, saved: Saved) -> Result<Observation> {
        let o = saved.observation;
        if saved.schema_version != 1
            || saved.mode != "live"
            || saved.target != *self
            || saved.source_url != self.url().as_str()
            || !(1..=now()).contains(&o.observed_unix)
            || o.observed_utc != crate::hub_discovery::utc_timestamp(o.observed_unix)
            || !match (&o.access, o.http_status) {
                (Access::Linked { sha256, size_bytes }, 302 | 307) => {
                    *size_bytes > 0 && validation::validate_hex(sha256, 64).is_ok()
                }
                (Access::Gated, 401 | 403)
                | (Access::EntryMissing | Access::RevisionMissing, 404) => true,
                _ => false,
            }
        {
            return Err(invalid());
        }
        Ok(o)
    }

    fn observe(&self, http: &Http, url: &Url) -> Result<Observation> {
        let response = http.publisher_head(url)?;
        let status = response.status().as_u16();
        let headers = response.headers();
        let one = |name: &str| {
            let mut values = headers.get_all(name).iter();
            let first = values.next()?.to_str().ok()?;
            values.next().is_none().then_some(first)
        };
        let access = match (status, one("x-error-code")) {
            (401 | 403, Some("GatedRepo")) => Access::Gated,
            (404, Some("EntryNotFound")) => Access::EntryMissing,
            (404, Some("RevisionNotFound")) => Access::RevisionMissing,
            (302 | 307, None)
                if !headers.contains_key("x-error-code")
                    && one("x-repo-commit") == Some(self.revision.as_str())
                    && one("location").is_some_and(crate::http::trusted_hub_link)
                    && let Some(hash) = one("x-linked-etag")
                    && let hash = hash
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .unwrap_or(hash)
                    && validation::validate_hex(hash, 64).is_ok()
                    && let Some(size_bytes) = one("x-linked-size")
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| *n > 0) =>
            {
                Access::Linked {
                    sha256: hash.to_owned(),
                    size_bytes,
                }
            }
            _ => Access::Unknown,
        };
        let observed_unix = now();
        Ok(Observation {
            observed_unix,
            observed_utc: crate::hub_discovery::utc_timestamp(observed_unix),
            http_status: status,
            access,
        })
    }

    pub(crate) fn run(
        self,
        feeds: &[PathBuf],
        previous: Option<&Path>,
        replay: Option<&Path>,
        http: Option<&Http>,
    ) -> Result<Report> {
        let previous = previous.map(|p| self.load(p)).transpose()?;
        let context = if feeds.is_empty() {
            None
        } else {
            Some(Context::from_news(
                &self.repo,
                &news::read_feed_files(feeds, 30)?,
            ))
        };
        let url = self.url();
        let (mode, observation) = if let Some(path) = replay {
            ("replay", Some(self.load(path)?))
        } else if let Some(client) = http {
            ("live", Some(self.observe(client, &url)?))
        } else {
            ("preview", None)
        };
        if let (Some(old), Some(new)) = (&previous, &observation)
            && old.observed_unix >= new.observed_unix
        {
            return Err(invalid());
        }
        let change = compare(previous.as_ref(), observation.as_ref());
        Ok(Report {
            schema_version: 1,
            target: self,
            source_url: url.to_string(),
            mode,
            context,
            previous,
            observation,
            change,
            review_preservation: mode == "live" && change == "access_changed",
            network_contact: mode == "live",
            transfer_authorized: false,
            vault_mutated: false,
        })
    }
}

fn compare(previous: Option<&Observation>, current: Option<&Observation>) -> &'static str {
    match (previous.map(|o| &o.access), current.map(|o| &o.access)) {
        (_, None) => "unchecked",
        (_, Some(Access::Unknown)) => "inconclusive",
        (None, Some(_)) => "first_observation",
        (Some(a), Some(b)) if a == b => "unchanged",
        (Some(Access::Linked { .. }), Some(Access::Linked { .. })) => "identity_conflict",
        (
            Some(Access::Linked { .. }),
            Some(Access::Gated | Access::EntryMissing | Access::RevisionMissing),
        ) => "access_changed",
        (_, Some(Access::Linked { .. })) => "link_returned",
        _ => "different_error",
    }
}

#[derive(Default, Serialize)]
struct Context {
    reference_date: String,
    matching_stories: usize,
    stale: usize,
    service_notices: usize,
    conflicting: usize,
    deceptive_links: usize,
    unavailable_feeds: usize,
}

impl Context {
    fn from_news(repo: &str, inbox: &news::NewsInboxReport) -> Self {
        let mut context = Self {
            reference_date: inbox.reference_date.clone(),
            unavailable_feeds: inbox.unavailable_feed_count,
            ..Self::default()
        };
        for item in &inbox.items {
            if item
                .subject_repo
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(repo))
            {
                context.matching_stories += 1;
                context.stale += usize::from(item.stale);
                context.service_notices += usize::from(item.stance == "service_notice");
                context.conflicting += usize::from(item.contradictory);
                context.deceptive_links += usize::from(item.deceptive_link);
            }
        }
        context
    }
}

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    target: Target,
    source_url: String,
    mode: &'static str,
    previous: Option<Observation>,
    observation: Option<Observation>,
    context: Option<Context>,
    change: &'static str,
    review_preservation: bool,
    network_contact: bool,
    transfer_authorized: bool,
    vault_mutated: bool,
}

impl Report {
    pub(crate) fn complete(&self) -> bool {
        !matches!(self.change, "inconclusive" | "identity_conflict")
            && !self
                .context
                .as_ref()
                .is_some_and(|c| c.unavailable_feeds > 0)
    }
    pub(crate) fn render(&self) -> String {
        let mut lines = vec![
            format!("scout  {}  {}", self.mode, self.change.replace('_', " ")),
            self.source_url.clone(),
        ];
        for (label, o) in [("previous", &self.previous), ("current", &self.observation)] {
            if let Some(o) = o {
                let state = match &o.access {
                    Access::Linked { sha256, size_bytes } => {
                        format!("publisher link, {size_bytes} bytes, SHA-256 {sha256}")
                    }
                    Access::Gated => "access gated".into(),
                    Access::EntryMissing => "file not found".into(),
                    Access::RevisionMissing => "revision not found".into(),
                    Access::Unknown => "access unknown".into(),
                };
                lines.push(format!(
                    "{label}  {}  HTTP {}  {state}",
                    o.observed_utc, o.http_status
                ));
            }
        }
        if let Some(c) = &self.context {
            lines.push(format!("News leads only (as of {})  {} matching, {} service notices, {} stale, {} conflicting, {} deceptive links, {} feeds unavailable.",c.reference_date,c.matching_stories,c.service_notices,c.stale,c.conflicting,c.deceptive_links,c.unavailable_feeds));
        }
        let guidance = match (self.mode, self.change) {
            ("preview", _) => {
                "Use --check for one publisher metadata request. No files will be downloaded."
            }
            ("replay", _) => "Offline replay of supplied evidence. Current access remains unknown.",
            (_, "access_changed") => {
                "Review preservation of this exact file. Check your existing copies and rights before acting."
            }
            (_, "identity_conflict") => {
                "The same pin reports different bytes. Investigate before trusting either record."
            }
            (_, "inconclusive") => "Keep your last good observation. Retry later.",
            _ => "No new preservation recommendation. A link alone does not verify the file.",
        };
        lines.push(guidance.into());
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests;
