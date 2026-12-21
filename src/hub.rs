//! Resolve public repositories twice: a moving ref first, then its exact commit.
use crate::{
    Error, Inventory, Result,
    http::Http,
    integrity::verify_reader,
    inventory::{
        BaseDependency, EvidenceStatus, HashAlgorithm, LicenseEvidence, Role, Source, SourceFile,
        UpstreamHash,
    },
    licenses,
    plan::digest,
    validation::{normalize_repo, validate_hex, validate_revision},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use url::Url;

const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
/// A sharded weight index lists every tensor name. Large mixture-of-experts
/// releases publish indices of 5 to 20 MiB, so the index has its own bounded
/// ceiling. Every other metadata file stays at `METADATA_LIMIT`.
const WEIGHT_INDEX_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct Resolution {
    pub schema_version: u32,
    pub mode: &'static str,
    pub transfer_authorized: bool,
    pub inventory: Inventory,
    pub evidence: Vec<CapturedEvidence>,
    /// Terms files whose text could not be kept as evidence. Each stays in the
    /// selected set with its upstream identity. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub terms_not_captured: Vec<UncapturedTerms>,
}

/// A `policy` file whose text was not captured, and why: `not_utf8`,
/// `file_too_large`, `evidence_file_limit`, or `evidence_byte_limit`. It never
/// fails resolution and never affects the license verdict.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UncapturedTerms {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedEvidence {
    pub path: String,
    pub sha256: String,
    pub text: String,
}

#[derive(Deserialize)]
struct Metadata {
    id: String,
    sha: String,
    private: bool,
    gated: Value,
    #[serde(rename = "cardData")]
    card_data: Option<Value>,
    siblings: Vec<Sibling>,
}

#[derive(Deserialize)]
struct Sibling {
    rfilename: String,
    size: u64,
    #[serde(rename = "blobId")]
    blob_id: String,
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    sha256: String,
    size: u64,
}

pub fn resolve(repo: &str, revision: &str) -> Result<Resolution> {
    resolve_routed(repo, revision, None)
}

pub(crate) fn resolve_routed(
    repo: &str,
    revision: &str,
    proxy: Option<&str>,
) -> Result<Resolution> {
    resolve_with(
        &Http::routed(proxy)?,
        "https://huggingface.co",
        repo,
        revision,
    )
}

fn endpoint(base: &str, segments: &[&str]) -> Result<Url> {
    let mut url =
        Url::parse(base).map_err(|_| Error::new("invalid_source", "invalid source origin"))?;
    url.path_segments_mut()
        .map_err(|_| Error::new("invalid_source", "source cannot contain paths"))?
        .extend(segments);
    Ok(url)
}

fn metadata(http: &Http, base: &str, repo: &str, revision: &str) -> Result<Metadata> {
    let mut url = endpoint(base, &["api", "models", repo, "revision", revision])?;
    // Repository owner/name are distinct path segments; ref slashes stay encoded.
    let (owner, name) = repo.split_once('/').expect("validated repository");
    url.set_path("");
    url.path_segments_mut()
        .expect("HTTP origin")
        .extend(["api", "models", owner, name, "revision", revision]);
    url.set_query(Some("blobs=true"));
    let mut response = http
        .open(&url, None)
        .map_err(crate::http::source_status_for_rejected)?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(metadata_status(status));
    }
    let value: Metadata =
        serde_json::from_slice(&crate::http::read_body(&mut response, METADATA_LIMIT)?).map_err(
            |_| {
                Error::new(
                    "invalid_source_metadata",
                    "source lacks complete file sizes and identities",
                )
            },
        )?;
    validate_hex(&value.sha, 40)?;
    if value.id != repo {
        return Err(Error::new(
            "source_identity_changed",
            "source repository identity differs from request",
        ));
    }
    if value.private || value.gated != Value::Bool(false) {
        return Err(Error::new(
            "access_restricted",
            "only public, ungated repositories are supported",
        ));
    }
    Ok(value)
}

pub(crate) fn resolve_with(
    http: &Http,
    base: &str,
    repo: &str,
    revision: &str,
) -> Result<Resolution> {
    let repo = normalize_repo(repo)?;
    validate_revision(revision)?;
    let moving = metadata(http, base, &repo, revision)?;
    let pinned = metadata(http, base, &repo, &moving.sha)?;
    if pinned.sha != moving.sha {
        return Err(Error::new(
            "source_identity_changed",
            "pinned revision differs from resolved commit",
        ));
    }
    let license_id = pinned
        .card_data
        .as_ref()
        .and_then(|v| v.get("license"))
        .and_then(Value::as_str)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value.bytes().all(|byte| (0x20..0x7f).contains(&byte))
        })
        .unwrap_or("unknown")
        .to_owned();
    let mut files = Vec::new();
    for sibling in pinned.siblings {
        validate_hex(&sibling.blob_id, 40)?;
        let hash = if let Some(lfs) = sibling.lfs {
            if lfs.size != sibling.size {
                return Err(Error::new(
                    "invalid_source_metadata",
                    "LFS size disagrees with repository inventory",
                ));
            }
            validate_hex(&lfs.sha256, 64)?;
            UpstreamHash {
                algorithm: HashAlgorithm::Sha256,
                value: lfs.sha256,
            }
        } else {
            UpstreamHash {
                algorithm: HashAlgorithm::GitSha1,
                value: sibling.blob_id,
            }
        };
        let role = classify(&sibling.rfilename);
        // A GGUF weight is not part of the safetensors profile. A projector is never
        // required until a selected-derivative plan names it.
        let gguf_weight =
            role == Role::Weight && sibling.rfilename.to_ascii_lowercase().ends_with(".gguf");
        files.push(SourceFile {
            path: sibling.rfilename,
            size_bytes: sibling.size,
            upstream_hash: Some(hash),
            role,
            required: !gguf_weight
                && matches!(
                    role,
                    Role::Weight
                        | Role::Config
                        | Role::Tokenizer
                        | Role::License
                        | Role::Notice
                        | Role::Policy
                ),
        });
    }
    let paths = files
        .iter()
        .filter(|f| f.role == Role::License)
        .map(|f| f.path.clone())
        .collect::<Vec<_>>();
    let mut inventory = Inventory {
        schema_version: 1,
        source: Source {
            endpoint: "https://huggingface.co".into(),
            repo_type: "model".into(),
            repo_id: repo,
            requested_revision: revision.into(),
            resolved_revision: pinned.sha,
            gated: false,
            private: false,
        },
        complete: true,
        layout: "unsupported".into(),
        license: LicenseEvidence {
            license_id,
            status: EvidenceStatus::Unreviewed,
            paths,
        },
        files,
        base: declared_base(&pinned.card_data),
        tokenizer_directory: None,
    };
    inventory.validate()?;
    let mut evidence_files = inventory
        .files
        .iter()
        .filter(|f| matches!(f.role, Role::License | Role::Notice))
        .count();
    if evidence_files > 16 {
        return Err(Error::new(
            "too_many_evidence_files",
            "source exceeds the 16-file license evidence limit",
        ));
    }
    let mut evidence = Vec::new();
    let mut evidence_bytes = 0_u64;
    for file in inventory
        .files
        .iter()
        .filter(|f| matches!(f.role, Role::License | Role::Notice))
    {
        evidence_bytes = evidence_bytes.checked_add(file.size_bytes).ok_or_else(|| {
            Error::new(
                "metadata_too_large",
                "license evidence exceeds metadata limit",
            )
        })?;
        if evidence_bytes > METADATA_LIMIT {
            return Err(Error::new(
                "metadata_too_large",
                "license evidence exceeds metadata limit",
            ));
        }
        let bytes = fetch_file(http, base, &inventory.source, file)?;
        let text = String::from_utf8(bytes).map_err(|_| {
            Error::new("invalid_license_encoding", "license evidence must be UTF-8")
        })?;
        evidence.push(CapturedEvidence {
            path: file.path.clone(),
            sha256: digest(text.as_bytes()),
            text,
        });
    }
    // Terms files are captured and hashed after license evidence, inside the same
    // limits. They are never matched against a license template: the verdict
    // below reads only license paths and notice files. A terms file that cannot be
    // captured is recorded, stays selected, and never fails resolution.
    let mut terms_not_captured = Vec::new();
    for file in inventory.files.iter().filter(|f| f.role == Role::Policy) {
        let mut skip = |reason: &str| {
            terms_not_captured.push(UncapturedTerms {
                path: file.path.clone(),
                reason: reason.into(),
            });
        };
        if file.size_bytes > METADATA_LIMIT {
            skip("file_too_large");
            continue;
        }
        if evidence_files >= 16 {
            skip("evidence_file_limit");
            continue;
        }
        let Some(total) = evidence_bytes
            .checked_add(file.size_bytes)
            .filter(|total| *total <= METADATA_LIMIT)
        else {
            skip("evidence_byte_limit");
            continue;
        };
        evidence_files += 1;
        evidence_bytes = total;
        let bytes = fetch_file(http, base, &inventory.source, file)?;
        let Ok(text) = String::from_utf8(bytes) else {
            skip("not_utf8");
            continue;
        };
        evidence.push(CapturedEvidence {
            path: file.path.clone(),
            sha256: digest(text.as_bytes()),
            text,
        });
    }
    let license_texts = evidence
        .iter()
        .filter(|e| inventory.license.paths.contains(&e.path))
        .collect::<Vec<_>>();
    if !license_texts.is_empty() {
        let texts_match = license_texts
            .iter()
            .all(|e| licenses::matches(&inventory.license.license_id, &e.text));
        let notice_present = evidence.iter().any(|e| classify(&e.path) == Role::Notice);
        inventory.license.status = if !texts_match {
            EvidenceStatus::Conflicting
        } else if notice_present {
            EvidenceStatus::NoticePresent
        } else {
            EvidenceStatus::Matched
        };
    }
    if let Layout::Supported {
        tokenizer_directory,
    } = supported_layout(http, base, &inventory)?
    {
        inventory.layout = "transformers-safetensors-v1".into();
        if let Some(directory) = tokenizer_directory {
            adopt_tokenizer_directory(&mut inventory, directory);
            inventory.validate()?;
        }
    } else if gguf_only(&inventory) {
        inventory.layout = "gguf-v1".into();
        for file in &mut inventory.files {
            if file.role == Role::Weight && file.path.to_ascii_lowercase().ends_with(".gguf") {
                file.required = true;
            }
        }
    }
    inventory.files.sort_by(|a, b| a.path.cmp(&b.path));
    inventory.license.paths.sort();
    evidence.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Resolution {
        schema_version: 1,
        mode: "resolved_inventory",
        transfer_authorized: false,
        inventory,
        evidence,
        terms_not_captured,
    })
}

enum Layout {
    Unsupported,
    /// `transformers-safetensors-v1`. A tokenizer directory is named only when the
    /// root tokenizer needs repository code and a complete code-free one exists.
    Supported {
        tokenizer_directory: Option<String>,
    },
}

/// A remote-code mapping or an explicit `trust_remote_code` makes a loader import
/// repository code.
fn requires_code(value: &Value) -> bool {
    value.get("auto_map").is_some() || value.get("trust_remote_code") == Some(&Value::Bool(true))
}

/// Selects the code-free tokenizer directory for runtimes and marks repository
/// code as untrusted. Code is never fetched, selected, copied, imported, or run.
fn adopt_tokenizer_directory(inventory: &mut Inventory, directory: String) {
    for file in &mut inventory.files {
        if let Some((parent, name)) = file.path.split_once('/')
            && parent == directory
        {
            file.role = if name.starts_with("chat_template.") {
                Role::Template
            } else {
                Role::Tokenizer
            };
            file.required = true;
        } else if file.path.to_ascii_lowercase().ends_with(".py") {
            file.role = Role::RepositoryCode;
            file.required = false;
        }
    }
    inventory.tokenizer_directory = Some(directory);
}

/// Tokenizer classes that `tokenizers` and `transformers` provide without any
/// repository code. A directory naming another class is not accepted.
const CODE_FREE_TOKENIZER_CLASSES: [&str; 10] = [
    "PreTrainedTokenizerFast",
    // The generic class transformers 5 writes for a `tokenizer.json` backend,
    // as in the Qwen4 `tokenizer-compat` directory.
    "TokenizersBackend",
    "GPT2TokenizerFast",
    "LlamaTokenizerFast",
    "CodeLlamaTokenizerFast",
    "GemmaTokenizerFast",
    "Qwen2TokenizerFast",
    "BertTokenizerFast",
    "T5TokenizerFast",
    "BloomTokenizerFast",
];

/// Bound for reading a candidate directory's `tokenizer.json`. Large vocabularies
/// publish files of 10 to 20 MiB.
const TOKENIZER_JSON_LIMIT: u64 = 32 * 1024 * 1024;

/// A complete code-free tokenizer directory is one root directory, unique under
/// case-insensitive comparison, that:
/// - directly holds `tokenizer.json` and `tokenizer_config.json`;
/// - holds no file outside `CODE_FREE_TOKENIZER_NAMES` and no subdirectory;
/// - has a `tokenizer_config.json` of at most 2 MiB that is a JSON object with no
///   remote-code mapping, no `trust_remote_code`, and a `tokenizer_class` that is
///   absent or in `CODE_FREE_TOKENIZER_CLASSES`;
/// - has a `tokenizer.json` of at most 32 MiB that is a JSON object whose `model`
///   is an object.
///
/// None, several, or one that fails a check keeps the layout unsupported. This
/// does not prove a runtime can load the tokenizer or that it matches the root.
/// Return the candidate file without fetching its body until the weights close.
fn tokenizer_candidate<'a>(
    http: &Http,
    base: &str,
    inventory: &'a Inventory,
) -> Result<Option<(String, &'a SourceFile)>> {
    let mut by_dir =
        std::collections::BTreeMap::<String, (BTreeSet<&str>, Vec<(&str, &SourceFile)>)>::new();
    for file in &inventory.files {
        if let Some((parent, rest)) = file.path.split_once('/') {
            let entry = by_dir.entry(parent.to_ascii_lowercase()).or_default();
            entry.0.insert(parent);
            entry.1.push((rest, file));
        }
    }
    let mut complete = Vec::new();
    for (names, members) in by_dir.into_values() {
        // Two spellings of one directory are refused rather than merged.
        if names.len() != 1 {
            continue;
        }
        let Some(directory) = names.into_iter().next() else {
            continue;
        };
        if directory.starts_with('.') {
            continue;
        }
        let clean = members
            .iter()
            .all(|(rest, _)| !rest.contains('/') && CODE_FREE_TOKENIZER_NAMES.contains(rest));
        let has = |name: &str| members.iter().any(|(rest, _)| *rest == name);
        if clean && has("tokenizer.json") && has("tokenizer_config.json") {
            complete.push((directory, members));
        }
    }
    let [(directory, members)] = complete.as_slice() else {
        return Ok(None);
    };
    let member = |name: &str| {
        members
            .iter()
            .find(|(rest, _)| *rest == name)
            .map(|(_, file)| *file)
            .expect("a complete directory holds this file")
    };
    let config = member("tokenizer_config.json");
    if config.size_bytes > METADATA_LIMIT {
        return Ok(None);
    }
    let bytes = fetch_file(http, base, &inventory.source, config)?;
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(None);
    };
    let class_ok = match value.get("tokenizer_class") {
        None => true,
        Some(class) => class
            .as_str()
            .is_some_and(|class| CODE_FREE_TOKENIZER_CLASSES.contains(&class)),
    };
    if !value.is_object() || requires_code(&value) || !class_ok {
        return Ok(None);
    }
    let tokenizer = member("tokenizer.json");
    if tokenizer.size_bytes == 0 || tokenizer.size_bytes > TOKENIZER_JSON_LIMIT {
        return Ok(None);
    }
    Ok(Some(((*directory).to_owned(), tokenizer)))
}

fn fetch_file(http: &Http, base: &str, source: &Source, file: &SourceFile) -> Result<Vec<u8>> {
    fetch_bounded(http, base, source, file, METADATA_LIMIT)
}

fn fetch_bounded(
    http: &Http,
    base: &str,
    source: &Source,
    file: &SourceFile,
    limit: u64,
) -> Result<Vec<u8>> {
    if file.size_bytes > limit {
        let message = if limit == WEIGHT_INDEX_LIMIT {
            "weight index exceeds 64 MiB limit"
        } else {
            "metadata file exceeds 2 MiB limit"
        };
        return Err(Error::new("metadata_too_large", message));
    }
    let mut segments = source.repo_id.split('/').collect::<Vec<_>>();
    segments.extend(["resolve", &source.resolved_revision]);
    segments.extend(file.path.split('/'));
    let bytes = http.get(&endpoint(base, &segments)?, file.size_bytes)?;
    verify_reader(bytes.as_slice(), file)?;
    Ok(bytes)
}

/// Records the card's declared base repository. It does not resolve that repository
/// or fetch its license. A second publisher resolution stays outside this command.
fn declared_base(card: &Option<Value>) -> Option<BaseDependency> {
    let value = card.as_ref()?.get("base_model")?;
    let text = value
        .as_str()
        .or_else(|| value.as_array().and_then(|items| items.first())?.as_str())?;
    let repo_id = normalize_repo(text).ok()?;
    Some(BaseDependency {
        repo_id,
        revision: None,
        license_id: String::new(),
        license_status: None,
        license_paths: Vec::new(),
    })
}

fn classify(path: &str) -> Role {
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "license" | "license.txt" | "license.md" | "copying" | "copying.txt"
    ) {
        return Role::License;
    }
    if matches!(name.as_str(), "notice" | "notice.txt" | "notice.md") {
        return Role::Notice;
    }
    if name.ends_with(".gguf") {
        return if name.contains("mmproj") {
            Role::Projector
        } else {
            Role::Weight
        };
    }
    if path.contains('/') {
        return Role::Other;
    }
    match name.as_str() {
        "config.json" | "generation_config.json" | "model.safetensors.index.json" => Role::Config,
        "tokenizer.json"
        | "tokenizer_config.json"
        | "special_tokens_map.json"
        | "added_tokens.json"
        | "vocab.json"
        | "vocab.txt"
        | "merges.txt"
        | "tokenizer.model"
        | "spiece.model" => Role::Tokenizer,
        "chat_template.jinja" | "chat_template.json" => Role::Template,
        "readme.md" => Role::Documentation,
        _ if is_policy_name(&name) => Role::Policy,
        "model.safetensors" => Role::Weight,
        _ if name.starts_with("model-") && name.ends_with(".safetensors") => Role::Weight,
        _ if name.ends_with(".gguf") && name.contains("mmproj") => Role::Projector,
        _ if name.ends_with(".gguf") => Role::Weight,
        _ => Role::Other,
    }
}

/// Publisher terms that ship beside a license. The list is explicit: a root file
/// whose lowercase name is one of these stems, bare or with `.md` or `.txt`.
const POLICY_STEMS: [&str; 6] = [
    "usage_policy",
    "usage-policy",
    "use_policy",
    "use-policy",
    "acceptable_use_policy",
    "acceptable-use-policy",
];

pub(crate) fn is_policy_name(lowercase: &str) -> bool {
    let stem = lowercase
        .strip_suffix(".md")
        .or_else(|| lowercase.strip_suffix(".txt"))
        .unwrap_or(lowercase);
    POLICY_STEMS.contains(&stem)
}

/// Files a complete code-free tokenizer directory may hold. `tokenizer.json` and
/// `tokenizer_config.json` are both required; any other name disqualifies it.
const CODE_FREE_TOKENIZER_NAMES: [&str; 11] = [
    "tokenizer.json",
    "tokenizer_config.json",
    "special_tokens_map.json",
    "added_tokens.json",
    "vocab.json",
    "vocab.txt",
    "merges.txt",
    "tokenizer.model",
    "spiece.model",
    "chat_template.jinja",
    "chat_template.json",
];

fn gguf_only(inventory: &Inventory) -> bool {
    let mut gguf = false;
    for file in &inventory.files {
        let name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.ends_with(".safetensors") {
            return false;
        }
        if name.ends_with(".gguf") {
            gguf = true;
        }
    }
    gguf
}

fn metadata_status(status: u16) -> Error {
    match status {
        401 => Error::new(
            "repository_not_found_or_private",
            "repository was not found or is private; Hugging Face answers HTTP 401 for both",
        ),
        404 => Error::new(
            "revision_not_found",
            "revision was not found; check the branch, tag, or commit",
        ),
        _ => Error::new("source_status", format!("source returned HTTP {status}")),
    }
}

fn supported_layout(http: &Http, base: &str, inventory: &Inventory) -> Result<Layout> {
    let Some(config) = inventory.files.iter().find(|f| f.path == "config.json") else {
        return Ok(Layout::Unsupported);
    };
    let bytes = fetch_file(http, base, &inventory.source, config)?;
    let config: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("invalid_layout", "config.json is invalid JSON"))?;
    if !config.is_object()
        || requires_code(&config)
        || config.get("model_type").and_then(Value::as_str).is_none()
    {
        return Ok(Layout::Unsupported);
    }
    let mut root_needs_code = false;
    if let Some(tokenizer_config) = inventory
        .files
        .iter()
        .find(|f| f.path == "tokenizer_config.json")
    {
        let bytes = fetch_file(http, base, &inventory.source, tokenizer_config)?;
        let tokenizer_config: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::new("invalid_layout", "tokenizer_config.json is invalid JSON"))?;
        if !tokenizer_config.is_object() {
            return Ok(Layout::Unsupported);
        }
        root_needs_code = requires_code(&tokenizer_config);
    }
    let root_tokenizer = inventory.files.iter().any(|f| {
        matches!(
            f.path.as_str(),
            "tokenizer.json" | "tokenizer.model" | "spiece.model"
        )
    });
    let root_tiktoken = inventory.files.iter().any(|f| {
        let name = f.path.to_ascii_lowercase();
        !name.contains('/') && (name == "tiktoken.model" || name.ends_with(".tiktoken"))
    });
    let candidate = if !root_needs_code && root_tokenizer {
        None
    } else if root_needs_code || root_tiktoken {
        // The root tokenizer needs repository code. Only a complete code-free
        // tokenizer directory can stand in; without one the layout stays unsupported.
        match tokenizer_candidate(http, base, inventory)? {
            Some(pair) => Some(pair),
            None => return Ok(Layout::Unsupported),
        }
    } else {
        return Ok(Layout::Unsupported);
    };
    let weights: BTreeSet<_> = inventory
        .files
        .iter()
        .filter(|f| {
            f.role == Role::Weight
                && !f.path.contains('/')
                && f.path.to_ascii_lowercase().ends_with(".safetensors")
        })
        .map(|f| f.path.as_str())
        .collect();
    let index = inventory
        .files
        .iter()
        .find(|f| f.path == "model.safetensors.index.json");
    let closed = if let Some(index) = index {
        let bytes = fetch_bounded(http, base, &inventory.source, index, WEIGHT_INDEX_LIMIT)?;
        let Some(shards) = parse_weight_index_shards(&bytes)? else {
            return Ok(Layout::Unsupported);
        };
        let owned_weights: BTreeSet<String> = weights.iter().map(|s| (*s).to_owned()).collect();
        !shards.is_empty() && shards == owned_weights && !weights.contains("model.safetensors")
    } else {
        weights == BTreeSet::from(["model.safetensors"])
    };
    if !closed {
        return Ok(Layout::Unsupported);
    }
    let tokenizer_directory = if let Some((directory, tokenizer)) = candidate {
        let bytes = fetch_bounded(
            http,
            base,
            &inventory.source,
            tokenizer,
            TOKENIZER_JSON_LIMIT,
        )?;
        if !tokenizer_json_has_model_object(&bytes) {
            return Ok(Layout::Unsupported);
        }
        Some(directory)
    } else {
        None
    };
    Ok(Layout::Supported {
        tokenizer_directory,
    })
}

/// Parse `model.safetensors.index.json` without allocating a DOM for every tensor entry.
/// Returns `Ok(None)` when the JSON has a valid structure but `weight_map` is not an
/// object mapping keys to strings.
fn parse_weight_index_shards(bytes: &[u8]) -> Result<Option<BTreeSet<String>>> {
    struct StringOrInvalid(Option<String>);
    impl<'de> Deserialize<'de> for StringOrInvalid {
        fn deserialize<D: serde::Deserializer<'de>>(
            deserializer: D,
        ) -> std::result::Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = StringOrInvalid;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("any JSON value")
                }
                fn visit_str<E: serde::de::Error>(
                    self,
                    v: &str,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(Some(v.to_owned())))
                }
                fn visit_string<E: serde::de::Error>(
                    self,
                    v: String,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(Some(v)))
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    _: bool,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(None))
                }
                fn visit_i64<E: serde::de::Error>(
                    self,
                    _: i64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(None))
                }
                fn visit_u64<E: serde::de::Error>(
                    self,
                    _: u64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(None))
                }
                fn visit_f64<E: serde::de::Error>(
                    self,
                    _: f64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(None))
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(None))
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(StringOrInvalid(None))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                    Ok(StringOrInvalid(None))
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while map
                        .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                        .is_some()
                    {}
                    Ok(StringOrInvalid(None))
                }
            }
            deserializer.deserialize_any(V)
        }
    }

    struct WeightMapOrInvalid(Option<BTreeSet<String>>);
    impl<'de> Deserialize<'de> for WeightMapOrInvalid {
        fn deserialize<D: serde::de::Deserializer<'de>>(
            deserializer: D,
        ) -> std::result::Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = WeightMapOrInvalid;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("any JSON value")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    let mut shards = Some(BTreeSet::new());
                    while let Some((_k, val)) =
                        map.next_entry::<serde::de::IgnoredAny, StringOrInvalid>()?
                    {
                        match (val.0, &mut shards) {
                            (Some(s), Some(set)) => {
                                set.insert(s);
                            }
                            _ => shards = None,
                        }
                    }
                    Ok(WeightMapOrInvalid(shards))
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    _: bool,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_i64<E: serde::de::Error>(
                    self,
                    _: i64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_u64<E: serde::de::Error>(
                    self,
                    _: u64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_f64<E: serde::de::Error>(
                    self,
                    _: f64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_str<E: serde::de::Error>(
                    self,
                    _: &str,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(WeightMapOrInvalid(None))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                    Ok(WeightMapOrInvalid(None))
                }
            }
            deserializer.deserialize_any(V)
        }
    }

    struct Root(Option<BTreeSet<String>>);
    impl<'de> Deserialize<'de> for Root {
        fn deserialize<D: serde::de::Deserializer<'de>>(
            deserializer: D,
        ) -> std::result::Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Root;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("JSON value")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    let mut result = None;
                    while let Some(key) = map.next_key::<String>()? {
                        if key == "weight_map" {
                            result = map.next_value::<WeightMapOrInvalid>()?.0;
                        } else {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                    Ok(Root(result))
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    _: bool,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_i64<E: serde::de::Error>(
                    self,
                    _: i64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_u64<E: serde::de::Error>(
                    self,
                    _: u64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_f64<E: serde::de::Error>(
                    self,
                    _: f64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_str<E: serde::de::Error>(
                    self,
                    _: &str,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(Root(None))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                    Ok(Root(None))
                }
            }
            deserializer.deserialize_any(V)
        }
    }

    let root: Root = serde_json::from_slice(bytes)
        .map_err(|_| Error::new("invalid_layout", "weight index is invalid JSON"))?;
    Ok(root.0)
}

/// Check that `tokenizer.json` parses as a JSON object whose `"model"` value is an object,
/// skipping all vocabulary arrays without DOM allocation.
fn tokenizer_json_has_model_object(bytes: &[u8]) -> bool {
    struct IsObject(bool);
    impl<'de> Deserialize<'de> for IsObject {
        fn deserialize<D: serde::de::Deserializer<'de>>(
            deserializer: D,
        ) -> std::result::Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = IsObject;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("JSON value")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while map
                        .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                        .is_some()
                    {}
                    Ok(IsObject(true))
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    _: bool,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_i64<E: serde::de::Error>(
                    self,
                    _: i64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_u64<E: serde::de::Error>(
                    self,
                    _: u64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_f64<E: serde::de::Error>(
                    self,
                    _: f64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_str<E: serde::de::Error>(
                    self,
                    _: &str,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                    Ok(IsObject(false))
                }
            }
            deserializer.deserialize_any(V)
        }
    }

    struct Root(bool);
    impl<'de> Deserialize<'de> for Root {
        fn deserialize<D: serde::de::Deserializer<'de>>(
            deserializer: D,
        ) -> std::result::Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Root;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("JSON value")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    let mut ok = false;
                    while let Some(key) = map.next_key::<String>()? {
                        if key == "model" {
                            ok = map.next_value::<IsObject>()?.0;
                        } else {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                    Ok(Root(ok))
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    _: bool,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_i64<E: serde::de::Error>(
                    self,
                    _: i64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_u64<E: serde::de::Error>(
                    self,
                    _: u64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_f64<E: serde::de::Error>(
                    self,
                    _: f64,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_str<E: serde::de::Error>(
                    self,
                    _: &str,
                ) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                    Ok(Root(false))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> std::result::Result<Self::Value, A::Error> {
                    while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                    Ok(Root(false))
                }
            }
            deserializer.deserialize_any(V)
        }
    }

    serde_json::from_slice::<Root>(bytes).is_ok_and(|root| root.0)
}

#[cfg(test)]
mod tests;
