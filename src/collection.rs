//! Shared collection file. Preview lists explicit entries. Store writes that list and does not download it. Remove deletes one stored list and does not delete archived revisions. Custody reports exact catalog matches and does not hash files. A 40-character lowercase hex revision is named `commit`; any other accepted revision is named `name`. That label is not a resolution. When every matching manifest records `size_bytes` and those totals agree, the report shows that sum. A category ceiling is charged only when every entry that names it has that sum. An unmeasured entry is not charged, and a partial sum is not reported. Export writes one stored list back to schema 1. Diff compares one schema 1 file with the stored list and does not change either.
use crate::{Error, Result};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 100;
const MAX_NAME: usize = 80;
const MAX_NOTE: usize = 200;
const MAX_LABEL: usize = 64;
const REPRESENTATIONS: &[&str] = &[
    "original-required",
    "original-preferred",
    "selected-derivative",
];
/// Kit slot names. A ceiling does not fill a slot or assign an entry to one.
const CATEGORIES: &[&str] = &[
    "text",
    "coding",
    "vision",
    "image_generation",
    "video_generation",
    "speech_to_text",
    "text_to_speech",
    "embeddings",
    "reference",
];

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionReport {
    pub schema_version: u32,
    pub action: &'static str,
    pub supported: bool,
    pub name: String,
    pub replica: Option<String>,
    pub ceilings: Vec<CategoryCeiling>,
    pub entries: Vec<CollectionEntry>,
    pub entry_count: usize,
    pub shared_bases: Vec<SharedBase>,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    /// Store replaces one named list. Preview, show, list, and remove leave this false.
    pub replaced: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionEntry {
    pub repo_id: String,
    pub revision: String,
    pub note: String,
    /// The operator's written choice. Absent means the file did not choose.
    pub representation: Option<String>,
    /// Kit slot names the operator wrote. Empty means the file did not assign any.
    pub categories: Vec<String>,
    /// Declared base repository. Absent means the file did not name one.
    pub base_repo: Option<String>,
    /// Declared base revision. Absent means the file did not establish one.
    pub base_revision: Option<String>,
    /// Preview does not fetch or verify the declared base.
    pub base_preserved: bool,
    /// The operator's written attribution. Absent means the file did not give one.
    pub evaluation: Option<EvaluationAttribution>,
    /// The operator's statement. Absent means the file did not state it.
    pub evidence: Option<String>,
    /// Preview does not open files to check this statement.
    pub evidence_checked: bool,
    /// Conversion or training statement. Absent means the file did not give one.
    pub provenance: Option<String>,
    /// Preview does not check this statement.
    pub provenance_verified: bool,
    /// Preview does not contact a publisher, so this stays false.
    pub resolved: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct EvaluationAttribution {
    pub source: String,
    pub name: String,
    pub value: String,
    /// Preview does not order entries by this text.
    pub ranked: bool,
}

const EVIDENCE: &[&str] = &["present", "missing"];

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CategoryCeiling {
    pub category: String,
    pub bytes: u64,
    /// The operator's written cap. Preview does not charge entries against it.
    pub applied: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SharedBase {
    pub base_repo: String,
    pub base_revision: String,
    /// How many entries name this exact base. Preview does not merge them.
    pub entry_count: usize,
    /// Preview does not drop an entry or claim a byte saving.
    pub deduplicated: bool,
}

pub fn preview(text: &str) -> Result<CollectionReport> {
    let table: toml::Table = toml::from_str(text)
        .map_err(|error| Error::new("invalid_collection", error.to_string()))?;
    if table
        .get("schema_version")
        .and_then(toml::Value::as_integer)
        != Some(1)
    {
        return Ok(empty_report(false));
    }
    reject_unknown(
        table.keys(),
        |key| {
            matches!(
                key,
                "schema_version" | "name" | "replica" | "entries" | "ceilings"
            )
        },
        "unknown field",
    )?;
    let name = required_string(&table, "name")?;
    check_text(&name, 1, MAX_NAME, "name")?;
    let replica = match table.get("replica") {
        None => None,
        Some(toml::Value::String(label)) => {
            check_label(label)?;
            Some(label.clone())
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "replica must be a volume label",
            ));
        }
    };
    let ceilings = parse_ceilings(&table)?;
    let Some(items) = table.get("entries").and_then(toml::Value::as_array) else {
        return Err(Error::new("invalid_collection", "entries must be an array"));
    };
    if items.len() > MAX_ENTRIES {
        return Err(Error::new(
            "invalid_collection",
            format!("a collection lists at most {MAX_ENTRIES} entries"),
        ));
    }
    let mut entries = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let entry = parse_entry(item)?;
        if !seen.insert((entry.repo_id.clone(), entry.revision.clone())) {
            return Err(Error::new(
                "invalid_collection",
                format!("duplicate entry {}@{}", entry.repo_id, entry.revision),
            ));
        }
        entries.push(entry);
    }
    let entry_count = entries.len();
    let shared_bases = shared_bases(&entries);
    Ok(CollectionReport {
        schema_version: 1,
        action: "preview",
        supported: true,
        name,
        replica,
        ceilings,
        entries,
        entry_count,
        shared_bases,
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        replaced: false,
        downloads_started: false,
        workspace_bytes: None,
    })
}

/// Write one parsed list into the catalog. An unknown schema is not stored.
pub fn store(config: &crate::Config, text: &str) -> Result<CollectionReport> {
    let mut report = preview(text)?;
    report.action = "store";
    if !report.supported {
        return Ok(report);
    }
    let replaced = crate::vault::write_collection(config, &report)?;
    report.action = "stored";
    report.vault_mutated = true;
    report.replaced = replaced;
    Ok(report)
}

/// Read one stored list. The catalog is not rewritten.
pub fn show(config: &crate::Config, name: &str) -> Result<CollectionReport> {
    check_text(name, 1, MAX_NAME, "name")?;
    crate::vault::read_collection(config, name)
}

/// Delete one stored list. Archived revisions stay.
pub fn remove(config: &crate::Config, name: &str) -> Result<CollectionReport> {
    check_text(name, 1, MAX_NAME, "name")?;
    crate::vault::remove_collection(config, name)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionCustody {
    pub schema_version: u32,
    pub action: &'static str,
    pub name: String,
    pub entries: Vec<CollectionCustodyEntry>,
    /// A text match is not a publisher resolution.
    pub resolved: bool,
    /// Recorded provenance strings are not checked again.
    pub provenance_verified: bool,
    /// Custody rows are not opened or hashed.
    pub evidence_checked: bool,
    /// Match order is the stored entry order, not a rank.
    pub ranked: bool,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
    /// Written caps. A ceiling is applied only when every entry that names it is measured.
    pub ceilings: Vec<CollectionCustodyCeiling>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionCustodyCeiling {
    pub category: String,
    pub bytes: u64,
    /// Sum of `measured_bytes` when every entry that names this category is measured.
    /// Absent when no entry names it, any named entry is unmeasured, or the sum overflows.
    pub charged_bytes: Option<u64>,
    /// True only when `charged_bytes` is present. Not a reservation and not an approval.
    pub applied: bool,
    /// Present only when applied. True when the sum is at most the written cap.
    pub within_written_cap: Option<bool>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CustodyPlan {
    pub plan_id: String,
    pub volume_label: String,
    /// This plan's manifest total. Absent when that manifest does not parse.
    /// Not a charge and not a reason to drop the plan.
    pub measured_bytes: Option<u64>,
    /// Replica rows stored for this plan id. A replica is not a custody row and is not dropped.
    pub replica_rows: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionCustodyEntry {
    pub repo_id: String,
    pub revision: String,
    /// Custody rows with this exact repository and revision text.
    pub custody_rows: u64,
    /// Distinct provenance strings on those rows, in plan id order. Not rechecked.
    pub provenances: Vec<String>,
    /// Custody plan ids in plan id order. Listing an id does not drop or merge that plan.
    pub plan_ids: Vec<String>,
    /// The same plans, with the stored volume and that plan's own manifest total.
    /// A missing total does not drop the plan.
    pub plans: Vec<CustodyPlan>,
    /// Other entries in this stored list that name this repository and revision as a declared base.
    /// The count does not fetch that base and does not retire this entry.
    pub dependents: u64,
    /// Always false. This report does not retire a copy.
    pub retired: bool,
    /// Why this entry is not retired, in fixed order. The list always ends with the missing approval.
    pub blocks: Vec<&'static str>,
    /// `commit` for 40 lowercase hex characters. `name` for any other accepted revision.
    /// The label is not a publisher resolution.
    pub revision_shape: &'static str,
    /// Sum of stored `size_bytes` when every matching manifest parses and the totals agree.
    /// Absent when nothing is recorded or the manifests do not agree. Not a charge by itself.
    pub measured_bytes: Option<u64>,
    /// True only when this measured entry was included in an applied category ceiling.
    pub charged: bool,
}

/// Reasons a stored entry is not retired. The last reason is always the missing approval.
///
/// `upstream` is `Some(true)` while a recorded upstream loss is open and `Some(false)`
/// after a later watch saw the source again. A copy stays protected either way.
pub(crate) fn retirement_blocks(
    custody_rows: u64,
    dependents: u64,
    upstream: Option<bool>,
    history_unknown: bool,
    explicitly_protected: bool,
) -> Vec<&'static str> {
    let mut blocks = Vec::new();
    if custody_rows == 0 {
        blocks.push("no sealed copy");
    } else if custody_rows == 1 {
        blocks.push("last sealed copy");
    }
    if dependents > 0 {
        blocks.push("declared dependents");
    }
    match upstream {
        Some(true) => blocks.push("upstream unavailable"),
        Some(false) => blocks.push("upstream was unavailable"),
        None => {}
    }
    if history_unknown {
        blocks.push("upstream history unknown after recovery");
    }
    if explicitly_protected {
        blocks.push("explicitly protected");
    }
    blocks.push("retirement is not approved");
    blocks
}

/// Sum `size_bytes` in one stored manifest. A manifest that does not parse is not a size.
pub(crate) fn measured_total(manifest: &str) -> Option<u64> {
    use serde::de::{
        Deserialize, Deserializer, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer,
    };

    // Request a JSON object explicitly. A derived struct alone would also
    // accept [123] in place of {"size_bytes":123}.
    struct FileSize(u64);
    impl<'de> Deserialize<'de> for FileSize {
        fn deserialize<D: Deserializer<'de>>(
            deserializer: D,
        ) -> std::result::Result<Self, D::Error> {
            struct Object;
            impl<'de> Visitor<'de> for Object {
                type Value = FileSize;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a manifest file object")
                }

                fn visit_map<M: MapAccess<'de>>(
                    self,
                    map: M,
                ) -> std::result::Result<FileSize, M::Error> {
                    #[derive(serde::Deserialize)]
                    struct Size {
                        size_bytes: u64,
                    }
                    let size = Size::deserialize(MapAccessDeserializer::new(map))?;
                    Ok(FileSize(size.size_bytes))
                }
            }
            deserializer.deserialize_map(Object)
        }
    }

    struct Total;
    impl<'de> Visitor<'de> for Total {
        type Value = u64;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an array of manifest files")
        }

        fn visit_seq<S: SeqAccess<'de>>(self, mut files: S) -> std::result::Result<u64, S::Error> {
            let mut total = 0u64;
            while let Some(FileSize(size)) = files.next_element()? {
                total = total.checked_add(size).ok_or_else(|| {
                    <S::Error as serde::de::Error>::custom("manifest size overflow")
                })?;
            }
            Ok(total)
        }
    }
    let mut input = serde_json::Deserializer::from_str(manifest);
    let total = input.deserialize_seq(Total).ok()?;
    input.end().ok()?;
    Some(total)
}

/// Classify revision text. This does not contact a publisher or hash a file.
pub(crate) fn revision_shape(revision: &str) -> &'static str {
    if crate::validation::validate_hex(revision, 40).is_ok() {
        "commit"
    } else {
        "name"
    }
}

/// Charge each written ceiling from measured entries that name its category.
/// An unmeasured entry is omitted. A partial sum is not a charge.
pub(crate) fn charge_ceilings(
    ceilings: &[CategoryCeiling],
    entries: &[CollectionEntry],
    measured: &[Option<u64>],
) -> Vec<CollectionCustodyCeiling> {
    ceilings
        .iter()
        .map(|ceiling| {
            let mut charged = None;
            if measured.len() == entries.len() {
                let mut sum = 0u64;
                let mut named = false;
                let mut complete = true;
                for (entry, size) in entries.iter().zip(measured) {
                    if !entry
                        .categories
                        .iter()
                        .any(|category| category == &ceiling.category)
                    {
                        continue;
                    }
                    named = true;
                    match size {
                        Some(size) => match sum.checked_add(*size) {
                            Some(next) => sum = next,
                            None => complete = false,
                        },
                        None => complete = false,
                    }
                }
                if named && complete {
                    charged = Some(sum);
                }
            }
            CollectionCustodyCeiling {
                category: ceiling.category.clone(),
                bytes: ceiling.bytes,
                charged_bytes: charged,
                applied: charged.is_some(),
                within_written_cap: charged.map(|sum| sum <= ceiling.bytes),
            }
        })
        .collect()
}

/// Count custody rows that match one stored list and say why none of them is retired.
/// Nothing is dropped, merged, hashed, or downloaded.
pub fn custody(config: &crate::Config, name: &str) -> Result<CollectionCustody> {
    check_text(name, 1, MAX_NAME, "name")?;
    let (stored, mut entries) = crate::vault::custody_matches(config, name)?;
    let measured: Vec<Option<u64>> = entries.iter().map(|entry| entry.measured_bytes).collect();
    let ceilings = charge_ceilings(&stored.ceilings, &stored.entries, &measured);
    for (entry, stored_entry) in entries.iter_mut().zip(&stored.entries) {
        entry.charged = entry.measured_bytes.is_some()
            && stored_entry.categories.iter().any(|category| {
                ceilings
                    .iter()
                    .any(|ceiling| ceiling.applied && ceiling.category == *category)
            });
    }
    Ok(CollectionCustody {
        schema_version: 1,
        action: "custody",
        name: stored.name,
        entries,
        ceilings,
        resolved: false,
        provenance_verified: false,
        evidence_checked: false,
        ranked: false,
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        downloads_started: false,
        workspace_bytes: None,
    })
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionSelection {
    pub schema_version: u32,
    pub action: &'static str,
    pub supported: bool,
    pub name: String,
    pub evaluation_source: Option<String>,
    pub evaluation_name: Option<String>,
    pub evaluation_value: Option<String>,
    pub category: Option<String>,
    pub representation: Option<String>,
    /// Matching entries in stored order. This is not a rank.
    pub matches: Vec<CollectionEntry>,
    pub ranked: bool,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
}

/// Keep stored entries whose written text matches every named constraint.
///
/// `evaluation_value` is exact text, not a score. An unknown schema does not open the catalog.
pub fn select(config: &crate::Config, name: &str, text: &str) -> Result<CollectionSelection> {
    check_text(name, 1, MAX_NAME, "name")?;
    let table: toml::Table =
        toml::from_str(text).map_err(|error| Error::new("invalid_selection", error.to_string()))?;
    if table
        .get("schema_version")
        .and_then(toml::Value::as_integer)
        != Some(1)
    {
        return Ok(empty_selection(false, name));
    }
    let constraints = selection_constraints(&table)?;
    let stored = show(config, name)?;
    let matches = stored
        .entries
        .into_iter()
        .filter(|entry| selection_matches(entry, &constraints))
        .collect();
    Ok(CollectionSelection {
        schema_version: 1,
        action: "selected",
        supported: true,
        name: stored.name,
        evaluation_source: constraints.evaluation_source,
        evaluation_name: constraints.evaluation_name,
        evaluation_value: constraints.evaluation_value,
        category: constraints.category,
        representation: constraints.representation,
        matches,
        ranked: false,
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        downloads_started: false,
        workspace_bytes: None,
    })
}

struct SelectionConstraints {
    evaluation_source: Option<String>,
    evaluation_name: Option<String>,
    evaluation_value: Option<String>,
    category: Option<String>,
    representation: Option<String>,
}

fn empty_selection(supported: bool, name: &str) -> CollectionSelection {
    CollectionSelection {
        schema_version: 1,
        action: "selected",
        supported,
        name: if supported {
            name.to_string()
        } else {
            String::new()
        },
        evaluation_source: None,
        evaluation_name: None,
        evaluation_value: None,
        category: None,
        representation: None,
        matches: Vec::new(),
        ranked: false,
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        downloads_started: false,
        workspace_bytes: None,
    }
}

fn selection_constraints(table: &toml::Table) -> Result<SelectionConstraints> {
    for key in table.keys() {
        if !matches!(
            key.as_str(),
            "schema_version"
                | "evaluation_source"
                | "evaluation_name"
                | "evaluation_value"
                | "category"
                | "representation"
        ) {
            return Err(Error::new(
                "invalid_selection",
                format!("unknown field {key}"),
            ));
        }
    }
    let evaluation_source = selection_text(table, "evaluation_source")?;
    let evaluation_name = selection_text(table, "evaluation_name")?;
    let evaluation_value = selection_text(table, "evaluation_value")?;
    let category = selection_text(table, "category")?;
    let representation = selection_text(table, "representation")?;
    if let Some(category) = &category
        && !CATEGORIES.contains(&category.as_str())
    {
        return Err(Error::new(
            "invalid_selection",
            format!("unknown category {category}"),
        ));
    }
    if let Some(representation) = &representation
        && !REPRESENTATIONS.contains(&representation.as_str())
    {
        return Err(Error::new(
            "invalid_selection",
            format!("unknown representation {representation}"),
        ));
    }
    if evaluation_source.is_none()
        && evaluation_name.is_none()
        && evaluation_value.is_none()
        && category.is_none()
        && representation.is_none()
    {
        return Err(Error::new(
            "invalid_selection",
            "name a category, representation, or evaluation field",
        ));
    }
    Ok(SelectionConstraints {
        evaluation_source,
        evaluation_name,
        evaluation_value,
        category,
        representation,
    })
}

fn selection_text(table: &toml::Table, key: &str) -> Result<Option<String>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(value)) => {
            check_text(value, 1, MAX_NAME, key).map_err(|_| {
                Error::new(
                    "invalid_selection",
                    format!("{key} must be 1 to {MAX_NAME} characters without control characters"),
                )
            })?;
            Ok(Some(value.clone()))
        }
        Some(_) => Err(Error::new(
            "invalid_selection",
            format!("{key} must be a string"),
        )),
    }
}

fn selection_matches(entry: &CollectionEntry, constraints: &SelectionConstraints) -> bool {
    if let Some(source) = &constraints.evaluation_source {
        let Some(evaluation) = &entry.evaluation else {
            return false;
        };
        if evaluation.source != *source {
            return false;
        }
    }
    if let Some(name) = &constraints.evaluation_name {
        let Some(evaluation) = &entry.evaluation else {
            return false;
        };
        if evaluation.name != *name {
            return false;
        }
    }
    if let Some(value) = &constraints.evaluation_value {
        let Some(evaluation) = &entry.evaluation else {
            return false;
        };
        if evaluation.value != *value {
            return false;
        }
    }
    if let Some(category) = &constraints.category
        && !entry.categories.iter().any(|item| item == category)
    {
        return false;
    }
    if let Some(representation) = &constraints.representation
        && entry.representation.as_deref() != Some(representation)
    {
        return false;
    }
    true
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionExport {
    pub schema_version: u32,
    pub action: &'static str,
    pub name: String,
    pub path: PathBuf,
    /// The catalog is not rewritten.
    pub vault_mutated: bool,
    pub resolved: bool,
    pub ranked: bool,
    pub evidence_checked: bool,
    pub provenance_verified: bool,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
}

/// Write one stored list to a new schema 1 file. The catalog is not changed.
pub fn export(config: &crate::Config, name: &str, output: &Path) -> Result<CollectionExport> {
    check_text(name, 1, MAX_NAME, "name")?;
    let Some(file_name) = output.file_name() else {
        return Err(Error::new("export_failed", "output path needs a file name"));
    };
    let temp = output.with_file_name(format!("{}.export-tmp", file_name.to_string_lossy()));
    let stored = crate::vault::read_collection(config, name)?;
    publish_export(output, &temp, &document(&stored))?;
    Ok(CollectionExport {
        schema_version: 1,
        action: "exported",
        name: stored.name,
        path: output.to_path_buf(),
        vault_mutated: false,
        resolved: false,
        ranked: false,
        evidence_checked: false,
        provenance_verified: false,
        transfer_authorized: false,
        network_contact: false,
        downloads_started: false,
        workspace_bytes: None,
    })
}

fn document(report: &CollectionReport) -> String {
    let mut lines = vec![
        "# Stored collection. This file does not resolve or download entries.".to_string(),
        "schema_version = 1".to_string(),
        format!("name = {}", toml_basic(&report.name)),
    ];
    if let Some(replica) = &report.replica {
        lines.push(format!("replica = {}", toml_basic(replica)));
    }
    for ceiling in &report.ceilings {
        lines.push(String::new());
        lines.push("[[ceilings]]".to_string());
        lines.push(format!("category = {}", toml_basic(&ceiling.category)));
        lines.push(format!("bytes = {}", ceiling.bytes));
    }
    if report.entries.is_empty() {
        lines.push("entries = []".to_string());
    }
    for entry in &report.entries {
        lines.push(String::new());
        lines.push("[[entries]]".to_string());
        lines.push(format!("repo_id = {}", toml_basic(&entry.repo_id)));
        lines.push(format!("revision = {}", toml_basic(&entry.revision)));
        if !entry.note.is_empty() {
            lines.push(format!("note = {}", toml_basic(&entry.note)));
        }
        if let Some(representation) = &entry.representation {
            lines.push(format!("representation = {}", toml_basic(representation)));
        }
        if !entry.categories.is_empty() {
            let categories = entry
                .categories
                .iter()
                .map(|category| toml_basic(category))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("categories = [{categories}]"));
        }
        if let Some(base_repo) = &entry.base_repo {
            lines.push(format!("base_repo = {}", toml_basic(base_repo)));
        }
        if let Some(base_revision) = &entry.base_revision {
            lines.push(format!("base_revision = {}", toml_basic(base_revision)));
        }
        if let Some(evaluation) = &entry.evaluation {
            lines.push(format!(
                "evaluation_source = {}",
                toml_basic(&evaluation.source)
            ));
            lines.push(format!(
                "evaluation_name = {}",
                toml_basic(&evaluation.name)
            ));
            lines.push(format!(
                "evaluation_value = {}",
                toml_basic(&evaluation.value)
            ));
        }
        if let Some(evidence) = &entry.evidence {
            lines.push(format!("evidence = {}", toml_basic(evidence)));
        }
        if let Some(provenance) = &entry.provenance {
            lines.push(format!("provenance = {}", toml_basic(provenance)));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

fn toml_basic(value: &str) -> String {
    let mut encoded = String::from("\"");
    for character in value.chars() {
        match character {
            '\\' => encoded.push_str("\\\\"),
            '"' => encoded.push_str("\\\""),
            other => encoded.push(other),
        }
    }
    encoded.push('"');
    encoded
}

fn publish_export(output: &Path, temp: &Path, text: &str) -> Result<()> {
    let mut file = match OpenOptions::new().write(true).create_new(true).open(temp) {
        Ok(file) => file,
        Err(error) => {
            return Err(Error::new(
                "export_failed",
                format!("{}: {error}", output.display()),
            ));
        }
    };
    if let Err(error) = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(temp);
        return Err(Error::new(
            "export_failed",
            format!("{}: {error}", output.display()),
        ));
    }
    drop(file);
    if let Err(error) = std::fs::hard_link(temp, output) {
        let _ = std::fs::remove_file(temp);
        if output.exists() {
            return Err(Error::new(
                "output_exists",
                format!("refusing to overwrite {}", output.display()),
            ));
        }
        return Err(Error::new(
            "export_failed",
            format!("{}: {error}", output.display()),
        ));
    }
    let _ = std::fs::remove_file(temp);
    if let Some(parent) = output.parent() {
        let _ = crate::vault::sync_directory(parent);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionDiff {
    pub schema_version: u32,
    pub action: &'static str,
    pub supported: bool,
    pub name: String,
    /// True only when the parsed file fields equal the stored list.
    pub matches: bool,
    /// Parsed field groups that differ, in a fixed order. Empty when the lists match.
    pub changed: Vec<String>,
    pub resolved: bool,
    pub ranked: bool,
    pub evidence_checked: bool,
    pub provenance_verified: bool,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    /// The catalog and the file are not rewritten.
    pub vault_mutated: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
}

/// Compare one schema 1 file with the stored list of the same name.
///
/// Comments and key order are ignored. An unknown schema does not open the catalog.
pub fn diff(config: &crate::Config, text: &str) -> Result<CollectionDiff> {
    let file = preview(text)?;
    if !file.supported {
        return Ok(CollectionDiff {
            schema_version: 1,
            action: "diff",
            supported: false,
            name: String::new(),
            matches: false,
            changed: Vec::new(),
            resolved: false,
            ranked: false,
            evidence_checked: false,
            provenance_verified: false,
            transfer_authorized: false,
            network_contact: false,
            vault_mutated: false,
            downloads_started: false,
            workspace_bytes: None,
        });
    }
    let stored = show(config, &file.name)?;
    let changed = changed_fields(&file, &stored);
    Ok(CollectionDiff {
        schema_version: 1,
        action: "diff",
        supported: true,
        name: file.name,
        matches: changed.is_empty(),
        changed,
        resolved: false,
        ranked: false,
        evidence_checked: false,
        provenance_verified: false,
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        downloads_started: false,
        workspace_bytes: None,
    })
}

fn changed_fields(file: &CollectionReport, stored: &CollectionReport) -> Vec<String> {
    let mut changed = Vec::new();
    if file.replica != stored.replica {
        changed.push("replica".to_string());
    }
    if file.ceilings != stored.ceilings {
        changed.push("ceilings".to_string());
    }
    if file.entries != stored.entries {
        changed.push("entries".to_string());
    }
    if file.shared_bases != stored.shared_bases {
        changed.push("shared_bases".to_string());
    }
    changed
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionList {
    pub schema_version: u32,
    pub action: &'static str,
    pub collections: Vec<CollectionSummary>,
    pub next_after: Option<String>,
    /// Name order is not an evaluation rank.
    pub ranked: bool,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub downloads_started: bool,
    pub workspace_bytes: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionSummary {
    pub name: String,
    pub replica: Option<String>,
    pub entry_count: u64,
}

/// Page stored names in name order. This does not rank or download them.
pub fn list(config: &crate::Config, after: Option<&str>, limit: u32) -> Result<CollectionList> {
    if !(1..=100).contains(&limit) {
        return Err(Error::new(
            "invalid_collection",
            "collection page limit must be 1 through 100",
        ));
    }
    if let Some(after) = after {
        check_text(after, 1, MAX_NAME, "name")?;
    }
    let rows = crate::vault::list_collections(config, after.unwrap_or(""), limit + 1)?;
    let next_after = if rows.len() > limit as usize {
        Some(rows[limit as usize - 1].name.clone())
    } else {
        None
    };
    Ok(CollectionList {
        schema_version: 1,
        action: "list",
        collections: rows.into_iter().take(limit as usize).collect(),
        next_after,
        ranked: false,
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        downloads_started: false,
        workspace_bytes: None,
    })
}

fn empty_report(supported: bool) -> CollectionReport {
    CollectionReport {
        schema_version: 1,
        action: "preview",
        supported,
        name: String::new(),
        replica: None,
        ceilings: Vec::new(),
        entries: Vec::new(),
        entry_count: 0,
        shared_bases: Vec::new(),
        transfer_authorized: false,
        network_contact: false,
        vault_mutated: false,
        replaced: false,
        downloads_started: false,
        workspace_bytes: None,
    }
}

fn reject_unknown<'a>(
    keys: impl Iterator<Item = &'a String>,
    allowed: impl Fn(&str) -> bool,
    label: &str,
) -> Result<()> {
    let mut unknown: Vec<_> = keys.filter(|key| !allowed(key)).cloned().collect();
    unknown.sort();
    if let Some(key) = unknown.first() {
        return Err(Error::new("invalid_collection", format!("{label} {key}")));
    }
    Ok(())
}

fn required_string(table: &toml::Table, key: &str) -> Result<String> {
    match table.get(key) {
        Some(toml::Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(Error::new(
            "invalid_collection",
            format!("{key} must be a string"),
        )),
        None => Err(Error::new(
            "invalid_collection",
            format!("{key} is required"),
        )),
    }
}

fn check_text(value: &str, min: usize, max: usize, field: &str) -> Result<()> {
    let count = value.chars().count();
    if count < min || count > max || value.chars().any(|character| character.is_control()) {
        return Err(Error::new(
            "invalid_collection",
            format!("{field} must be {min} to {max} characters without control characters"),
        ));
    }
    Ok(())
}

fn check_label(label: &str) -> Result<()> {
    if label.is_empty()
        || label.len() > MAX_LABEL
        || !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(Error::new(
            "invalid_collection",
            "replica must be a volume label of letters, digits, '-' or '_'",
        ));
    }
    Ok(())
}

fn parse_entry(value: &toml::Value) -> Result<CollectionEntry> {
    let Some(table) = value.as_table() else {
        return Err(Error::new("invalid_collection", "an entry must be a table"));
    };
    reject_unknown(
        table.keys(),
        |key| {
            matches!(
                key,
                "repo_id"
                    | "revision"
                    | "note"
                    | "representation"
                    | "categories"
                    | "base_repo"
                    | "base_revision"
                    | "evaluation_source"
                    | "evaluation_name"
                    | "evaluation_value"
                    | "evidence"
                    | "provenance"
            )
        },
        "unknown entry field",
    )?;
    let repo_id = match table.get("repo_id") {
        Some(toml::Value::String(value)) => crate::validation::normalize_repo(value)?,
        Some(_) => {
            return Err(Error::new("invalid_collection", "repo_id must be a string"));
        }
        None => {
            return Err(Error::new("invalid_collection", "repo_id is required"));
        }
    };
    let revision = match table.get("revision") {
        Some(toml::Value::String(value)) => {
            crate::validation::validate_revision(value)?;
            value.clone()
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "revision must be a string",
            ));
        }
        None => {
            return Err(Error::new("invalid_collection", "revision is required"));
        }
    };
    let note = match table.get("note") {
        None => String::new(),
        Some(toml::Value::String(value)) => value.clone(),
        Some(_) => {
            return Err(Error::new("invalid_collection", "note must be a string"));
        }
    };
    if !note.is_empty() {
        check_text(&note, 1, MAX_NOTE, "note")?;
    }
    let representation = match table.get("representation") {
        None => None,
        Some(toml::Value::String(value)) if REPRESENTATIONS.contains(&value.as_str()) => {
            Some(value.clone())
        }
        Some(toml::Value::String(_)) => {
            return Err(Error::new(
                "invalid_collection",
                "representation must be original-required, original-preferred, or selected-derivative",
            ));
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "representation must be a string",
            ));
        }
    };
    let categories = parse_categories(table)?;
    let base_repo = match table.get("base_repo") {
        None => None,
        Some(toml::Value::String(value)) => Some(crate::validation::normalize_repo(value)?),
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "base_repo must be a string",
            ));
        }
    };
    let base_revision = match table.get("base_revision") {
        None => None,
        Some(toml::Value::String(value)) => {
            crate::validation::validate_revision(value)?;
            Some(value.clone())
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "base_revision must be a string",
            ));
        }
    };
    if base_revision.is_some() && base_repo.is_none() {
        return Err(Error::new(
            "invalid_collection",
            "base_revision requires base_repo",
        ));
    }
    if base_repo.as_deref() == Some(repo_id.as_str())
        && base_revision.as_deref() == Some(revision.as_str())
    {
        return Err(Error::new(
            "invalid_collection",
            "an entry cannot name itself as its base",
        ));
    }
    let evaluation = parse_evaluation(table)?;
    let evidence = match table.get("evidence") {
        None => None,
        Some(toml::Value::String(value)) if EVIDENCE.contains(&value.as_str()) => {
            Some(value.clone())
        }
        Some(toml::Value::String(_)) => {
            return Err(Error::new(
                "invalid_collection",
                "evidence must be present or missing",
            ));
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "evidence must be a string",
            ));
        }
    };
    let provenance = match table.get("provenance") {
        None => None,
        Some(toml::Value::String(value)) => {
            check_text(value, 1, MAX_NOTE, "provenance")?;
            Some(value.clone())
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "provenance must be a string",
            ));
        }
    };
    Ok(CollectionEntry {
        repo_id,
        revision,
        note,
        representation,
        categories,
        base_repo,
        base_revision,
        base_preserved: false,
        evaluation,
        evidence,
        evidence_checked: false,
        provenance,
        provenance_verified: false,
        resolved: false,
    })
}

fn parse_evaluation(table: &toml::Table) -> Result<Option<EvaluationAttribution>> {
    let source = optional_text(table, "evaluation_source")?;
    let name = optional_text(table, "evaluation_name")?;
    let value = optional_text(table, "evaluation_value")?;
    match (source, name, value) {
        (None, None, None) => Ok(None),
        (Some(source), Some(name), Some(value)) => Ok(Some(EvaluationAttribution {
            source,
            name,
            value,
            ranked: false,
        })),
        _ => Err(Error::new(
            "invalid_collection",
            "evaluation requires source, name, and value",
        )),
    }
}

fn optional_text(table: &toml::Table, key: &str) -> Result<Option<String>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(value)) => {
            check_text(value, 1, MAX_NAME, key)?;
            Ok(Some(value.clone()))
        }
        Some(_) => Err(Error::new(
            "invalid_collection",
            format!("{key} must be a string"),
        )),
    }
}

fn parse_categories(table: &toml::Table) -> Result<Vec<String>> {
    let Some(value) = table.get("categories") else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(Error::new(
            "invalid_collection",
            "categories must be an array",
        ));
    };
    if items.len() > CATEGORIES.len() {
        return Err(Error::new(
            "invalid_collection",
            format!("an entry lists at most {} categories", CATEGORIES.len()),
        ));
    }
    let mut categories = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let category = match item {
            toml::Value::String(value) if CATEGORIES.contains(&value.as_str()) => value.clone(),
            toml::Value::String(_) => {
                return Err(Error::new(
                    "invalid_collection",
                    "category must be text, coding, vision, image_generation, video_generation, speech_to_text, text_to_speech, embeddings, or reference",
                ));
            }
            _ => {
                return Err(Error::new(
                    "invalid_collection",
                    "categories must contain strings",
                ));
            }
        };
        if !seen.insert(category.clone()) {
            return Err(Error::new(
                "invalid_collection",
                format!("duplicate category {category}"),
            ));
        }
        categories.push(category);
    }
    Ok(categories)
}

pub(crate) fn shared_bases(entries: &[CollectionEntry]) -> Vec<SharedBase> {
    let mut groups: Vec<SharedBase> = Vec::new();
    for entry in entries {
        let Some(repo) = entry.base_repo.as_deref() else {
            continue;
        };
        let Some(revision) = entry.base_revision.as_deref() else {
            continue;
        };
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.base_repo == repo && group.base_revision == revision)
        {
            group.entry_count += 1;
        } else {
            groups.push(SharedBase {
                base_repo: repo.to_owned(),
                base_revision: revision.to_owned(),
                entry_count: 1,
                deduplicated: false,
            });
        }
    }
    groups.retain(|group| group.entry_count >= 2);
    groups
}

fn parse_ceilings(table: &toml::Table) -> Result<Vec<CategoryCeiling>> {
    let Some(value) = table.get("ceilings") else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(Error::new(
            "invalid_collection",
            "ceilings must be an array",
        ));
    };
    if items.len() > CATEGORIES.len() {
        return Err(Error::new(
            "invalid_collection",
            format!("a collection lists at most {} ceilings", CATEGORIES.len()),
        ));
    }
    let mut ceilings = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let ceiling = parse_ceiling(item)?;
        if !seen.insert(ceiling.category.clone()) {
            return Err(Error::new(
                "invalid_collection",
                format!("duplicate ceiling {}", ceiling.category),
            ));
        }
        ceilings.push(ceiling);
    }
    Ok(ceilings)
}

fn parse_ceiling(value: &toml::Value) -> Result<CategoryCeiling> {
    let Some(table) = value.as_table() else {
        return Err(Error::new(
            "invalid_collection",
            "a ceiling must be a table",
        ));
    };
    reject_unknown(
        table.keys(),
        |key| matches!(key, "category" | "bytes"),
        "unknown ceiling field",
    )?;
    let category = match table.get("category") {
        Some(toml::Value::String(value)) if CATEGORIES.contains(&value.as_str()) => value.clone(),
        Some(toml::Value::String(_)) => {
            return Err(Error::new(
                "invalid_collection",
                "category must be text, coding, vision, image_generation, video_generation, speech_to_text, text_to_speech, embeddings, or reference",
            ));
        }
        Some(_) => {
            return Err(Error::new(
                "invalid_collection",
                "category must be a string",
            ));
        }
        None => {
            return Err(Error::new("invalid_collection", "category is required"));
        }
    };
    let bytes = match table.get("bytes") {
        Some(toml::Value::Integer(value)) if *value >= 0 => *value as u64,
        Some(toml::Value::Integer(_)) => {
            return Err(Error::new(
                "invalid_collection",
                "bytes must be zero or greater",
            ));
        }
        Some(_) => {
            return Err(Error::new("invalid_collection", "bytes must be an integer"));
        }
        None => return Err(Error::new("invalid_collection", "bytes is required")),
    };
    Ok(CategoryCeiling {
        category,
        bytes,
        applied: false,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn manifest_sizes_stream_large_arrays_and_reject_partial_totals() {
        let file = r#"{"path":"part","size_bytes":10000000000000,"hashes":{"other":[1,2,3]}}"#;
        let manifest = format!("[{}]", vec![file; 10_000].join(","));
        assert_eq!(
            super::measured_total(&manifest),
            Some(100_000_000_000_000_000)
        );
        for bad in [
            r#"[[123]]"#,
            r#"[{"size_bytes":10},{"size_bytes":-1}]"#,
            r#"[{"size_bytes":10},{"size_bytes":1.5}]"#,
            r#"[{"size_bytes":10,"size_bytes":1}]"#,
            r#"[{"size_bytes":10}] []"#,
            r#"[{"size_bytes":10},{}]"#,
        ] {
            assert_eq!(super::measured_total(bad), None, "{bad}");
        }
    }

    use super::*;

    #[test]
    fn an_upstream_record_is_a_reason_to_keep_a_copy_before_the_approval() {
        assert_eq!(
            retirement_blocks(1, 0, Some(true), false, false),
            vec![
                "last sealed copy",
                "upstream unavailable",
                "retirement is not approved"
            ]
        );
        assert_eq!(
            retirement_blocks(2, 1, Some(false), false, true),
            vec![
                "declared dependents",
                "upstream was unavailable",
                "explicitly protected",
                "retirement is not approved"
            ]
        );
        assert_eq!(
            retirement_blocks(2, 0, None, false, false),
            vec!["retirement is not approved"]
        );
    }
    use clap::Parser;

    fn listed(body: &str) -> String {
        format!("schema_version = 1\nname = \"offline coding\"\nentries = []\n{body}")
    }

    fn one(repo: &str, revision: &str, note: &str) -> String {
        format!(
            "schema_version = 1\nname = \"offline coding\"\nreplica = \"backup\"\n[[entries]]\nrepo_id = \"{repo}\"\nrevision = \"{revision}\"\nnote = \"{note}\"\n"
        )
    }

    fn code(text: &str) -> String {
        preview(text).unwrap_err().code.to_string()
    }

    #[test]
    fn preview_lists_a_pinned_entry_and_does_not_resolve_it() {
        let report = preview(&one(
            "https://huggingface.co/example/model/",
            "0123456789abcdef0123456789abcdef01234567",
            "pinned",
        ))
        .unwrap();
        assert!(report.supported);
        assert_eq!(report.action, "preview");
        assert_eq!(report.name, "offline coding");
        assert_eq!(report.replica.as_deref(), Some("backup"));
        assert_eq!(report.entry_count, 1);
        assert_eq!(report.entries[0].repo_id, "example/model");
        assert!(report.entries[0].representation.is_none());
        assert!(report.entries[0].base_repo.is_none());
        assert!(report.entries[0].base_revision.is_none());
        assert!(!report.entries[0].base_preserved);
        assert!(report.ceilings.is_empty());
        assert!(!report.entries[0].resolved);
        assert!(!report.transfer_authorized);
        assert!(!report.network_contact);
        assert!(!report.vault_mutated);
        assert!(!report.downloads_started);
        assert!(report.workspace_bytes.is_none());
        let same_repo = one(
            "example/other",
            "0123456789abcdef0123456789abcdef01234567",
            "",
        );
        let report = preview(&same_repo).unwrap();
        assert!(report.entries[0].note.is_empty());
        assert_eq!(report.entries.len(), report.entry_count);
        let text = crate::present::render_collection(&report, false, 220);
        assert!(text.contains("unspecified"), "{text}");
        assert!(text.contains("unresolved"), "{text}");
        assert!(text.contains("base not declared"), "{text}");
        assert!(!text.contains("pinned"), "{text}");
        let chosen = format!(
            "{}\nrepresentation = \"original-required\"\n",
            one(
                "example/model",
                "0123456789abcdef0123456789abcdef01234567",
                "pinned",
            )
        );
        for value in [
            "original-required",
            "original-preferred",
            "selected-derivative",
        ] {
            let report = preview(&chosen.replace("original-required", value)).unwrap();
            assert_eq!(report.entries[0].representation.as_deref(), Some(value));
            assert!(!report.downloads_started);
            assert!(!report.entries[0].resolved);
        }
        assert_eq!(
            code(&chosen.replace("original-required", "original")),
            "invalid_collection"
        );
        assert_eq!(
            code(&chosen.replacen(
                "representation = \"original-required\"",
                "representation = 1",
                1
            )),
            "invalid_collection"
        );
    }

    #[test]
    fn the_example_file_previews_without_a_download() {
        let report = preview(include_str!("../examples/collection.toml")).unwrap();
        assert!(report.supported);
        assert_eq!(report.entries.len(), 2);
        assert_eq!(
            report.entries[0].representation.as_deref(),
            Some("original-required")
        );
        assert!(report.entries[0].base_repo.is_none());
        assert!(report.entries[0].categories.is_empty());
        assert!(report.entries[0].evaluation.is_none());
        assert!(report.entries[0].evidence.is_none());
        assert!(!report.entries[0].evidence_checked);
        assert!(report.entries[0].provenance.is_none());
        assert!(!report.entries[0].provenance_verified);
        assert!(!report.entries[0].base_preserved);
        assert_eq!(
            report.entries[1].base_repo.as_deref(),
            Some("example/model")
        );
        assert_eq!(
            report.entries[1].base_revision.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert!(!report.entries[1].base_preserved);
        assert!(!report.entries[1].resolved);
        assert_eq!(
            report.entries[1].categories,
            ["coding".to_string(), "text".to_string()]
        );
        let evaluation = report.entries[1].evaluation.as_ref().unwrap();
        assert_eq!(evaluation.source, "operator");
        assert_eq!(evaluation.name, "manual-review");
        assert_eq!(evaluation.value, "not scored");
        assert!(!evaluation.ranked);
        assert_eq!(report.entries[1].evidence.as_deref(), Some("missing"));
        assert!(!report.entries[1].evidence_checked);
        assert_eq!(
            report.entries[1].provenance.as_deref(),
            Some("stated conversion")
        );
        assert!(!report.entries[1].provenance_verified);
        assert!(!report.ceilings[0].applied);
        assert!(report.shared_bases.is_empty());
        assert_eq!(report.ceilings.len(), 1);
        assert_eq!(report.ceilings[0].category, "coding");
        assert_eq!(report.ceilings[0].bytes, 500_000_000_000);
        assert!(!report.ceilings[0].applied);
        assert!(!report.downloads_started);
        assert!(report.workspace_bytes.is_none());
    }

    #[test]
    fn an_unknown_schema_is_reported_and_not_parsed() {
        for text in [
            "",
            "schema_version = 2\nname = 1\n",
            "schema_version = \"1\"\n",
        ] {
            let report = preview(text).unwrap();
            assert!(!report.supported, "{text}");
            assert!(report.entries.is_empty());
            assert!(report.ceilings.is_empty());
            assert!(report.shared_bases.is_empty());
            assert!(!report.transfer_authorized);
            assert!(report.workspace_bytes.is_none());
        }
    }

    #[test]
    fn a_malformed_collection_names_the_field() {
        assert_eq!(code("["), "invalid_collection");
        assert!(!preview("[1]\n").unwrap().supported);
        assert_eq!(
            code("schema_version = 1\nalpha = 1\nzebra = 1\n"),
            "invalid_collection"
        );
        assert!(
            preview("schema_version = 1\nalpha = 1\nzebra = 1\n")
                .unwrap_err()
                .message
                .contains("alpha")
        );
        assert_eq!(code("schema_version = 1\n"), "invalid_collection");
        assert_eq!(
            code("schema_version = 1\nname = 1\nentries = []\n"),
            "invalid_collection"
        );
        assert_eq!(
            code("schema_version = 1\nname = \"\"\nentries = []\n"),
            "invalid_collection"
        );
        assert_eq!(
            code(&format!(
                "schema_version = 1\nname = \"{}\"\nentries = []\n",
                "n".repeat(81)
            )),
            "invalid_collection"
        );
        assert_eq!(
            code("schema_version = 1\nname = \"bad\\nname\"\nentries = []\n"),
            "invalid_collection"
        );
        assert_eq!(code(&listed("replica = 1")), "invalid_collection");
        assert_eq!(code(&listed("replica = \"\"")), "invalid_collection");
        assert_eq!(
            code(&listed(&format!("replica = \"{}\"", "r".repeat(65)))),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed("replica = \"has space\"")),
            "invalid_collection"
        );
        assert_eq!(
            code("schema_version = 1\nname = \"ok\"\n"),
            "invalid_collection"
        );
        assert_eq!(
            code("schema_version = 1\nname = \"ok\"\nentries = \"no\"\n"),
            "invalid_collection"
        );
        assert_eq!(code(&entries(101)), "invalid_collection");
        assert_eq!(
            preview("schema_version = 1\nname = \"ok\"\nentries = []\n")
                .unwrap()
                .entry_count,
            0
        );
        assert_eq!(preview(&entries(100)).unwrap().entry_count, 100);
        assert_eq!(
            code("schema_version = 1\nname = \"ok\"\nentries = [1]\n"),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry("repo_id = 1\nrevision = \"main\"\n")),
            "invalid_collection"
        );
        assert_eq!(code(&entry("revision = \"main\"\n")), "invalid_collection");
        assert_eq!(
            code(&entry("repo_id = \"not a repo\"\nrevision = \"main\"\n")),
            "invalid_repo"
        );
        assert_eq!(
            code(&entry("repo_id = \"example/model\"\nrevision = 1\n")),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry("repo_id = \"example/model\"\n")),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry("repo_id = \"example/model\"\nrevision = \"../x\"\n")),
            "invalid_revision"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nnote = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(&format!(
                "repo_id = \"example/model\"\nrevision = \"main\"\nnote = \"{}\"\n",
                "n".repeat(201)
            ))),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nnote = \"bad\\nnote\"\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nextra = 1\n"
            )),
            "invalid_collection"
        );
        let duplicate = "\
schema_version = 1
name = \"ok\"
[[entries]]
repo_id = \"example/model\"
revision = \"main\"
[[entries]]
repo_id = \"example/model\"
revision = \"main\"
";
        let error = preview(duplicate).unwrap_err();
        assert_eq!(error.code, "invalid_collection");
        assert!(error.message.contains("duplicate entry example/model@main"));
        assert_eq!(code(&listed("ceilings = 1\n")), "invalid_collection");
        assert_eq!(code(&listed("ceilings = [1]\n")), "invalid_collection");
        assert_eq!(
            code(&listed("[[ceilings]]\nbytes = 1\n")),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed("[[ceilings]]\ncategory = 1\nbytes = 1\n")),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed(
                "[[ceilings]]\ncategory = \"reasoning\"\nbytes = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed("[[ceilings]]\ncategory = \"coding\"\n")),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed("[[ceilings]]\ncategory = \"coding\"\nbytes = -1\n")),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed(
                "[[ceilings]]\ncategory = \"coding\"\nbytes = 1.0\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&listed(
                "[[ceilings]]\ncategory = \"coding\"\nbytes = 1\nextra = 1\n"
            )),
            "invalid_collection"
        );
        let duplicate_ceiling = listed(
            "[[ceilings]]\ncategory = \"coding\"\nbytes = 1\n[[ceilings]]\ncategory = \"coding\"\nbytes = 2\n",
        );
        let error = preview(&duplicate_ceiling).unwrap_err();
        assert_eq!(error.code, "invalid_collection");
        assert!(error.message.contains("duplicate ceiling coding"));
        let mut too_many = String::from("schema_version = 1\nname = \"ok\"\nentries = []\n");
        for _ in 0..10 {
            too_many.push_str("[[ceilings]]\ncategory = \"coding\"\nbytes = 1\n");
        }
        assert!(
            preview(&too_many)
                .unwrap_err()
                .message
                .contains("at most 9")
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"not a repo\"\n"
            )),
            "invalid_repo"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nbase_revision = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nbase_revision = \"../x\"\n"
            )),
            "invalid_revision"
        );
        let missing_repo = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nbase_revision = \"v1\"\n",
        ))
        .unwrap_err();
        assert!(
            missing_repo
                .message
                .contains("base_revision requires base_repo")
        );
        let itself = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"https://huggingface.co/example/model/\"\nbase_revision = \"main\"\n",
        ))
        .unwrap_err();
        assert!(itself.message.contains("cannot name itself"));
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\ncategories = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\ncategories = [1]\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\ncategories = [\"reasoning\"]\n"
            )),
            "invalid_collection"
        );
        let duplicate_category = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\ncategories = [\"coding\", \"coding\"]\n",
        ))
        .unwrap_err();
        assert!(
            duplicate_category
                .message
                .contains("duplicate category coding")
        );
        let mut too_many_categories =
            String::from("repo_id = \"example/model\"\nrevision = \"main\"\ncategories = [");
        for _ in 0..10 {
            too_many_categories.push_str("\"coding\",");
        }
        too_many_categories.push_str("]\n");
        assert!(
            preview(&entry(&too_many_categories))
                .unwrap_err()
                .message
                .contains("at most 9")
        );
        for partial in [
            "evaluation_source = \"operator\"\n",
            "evaluation_name = \"manual-review\"\n",
            "evaluation_value = \"not scored\"\n",
            "evaluation_source = \"operator\"\nevaluation_name = \"manual-review\"\n",
        ] {
            let error = preview(&entry(&format!(
                "repo_id = \"example/model\"\nrevision = \"main\"\n{partial}"
            )))
            .unwrap_err();
            assert_eq!(error.code, "invalid_collection");
            assert!(
                error
                    .message
                    .contains("evaluation requires source, name, and value")
            );
        }
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevaluation_source = \"operator\"\nevaluation_name = \"manual-review\"\nevaluation_value = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevaluation_source = \"\"\nevaluation_name = \"manual-review\"\nevaluation_value = \"not scored\"\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(&format!(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevaluation_source = \"operator\"\nevaluation_name = \"{}\"\nevaluation_value = \"not scored\"\n",
                "n".repeat(81)
            ))),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevaluation_source = \"bad\\nsource\"\nevaluation_name = \"manual-review\"\nevaluation_value = \"not scored\"\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevidence = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevidence = \"unknown\"\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nprovenance = 1\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nprovenance = \"\"\n"
            )),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(&format!(
                "repo_id = \"example/model\"\nrevision = \"main\"\nprovenance = \"{}\"\n",
                "p".repeat(201)
            ))),
            "invalid_collection"
        );
        assert_eq!(
            code(&entry(
                "repo_id = \"example/model\"\nrevision = \"main\"\nprovenance = \"bad\\ntext\"\n"
            )),
            "invalid_collection"
        );
    }

    #[test]
    fn provenance_is_recorded_and_not_verified() {
        let report = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nprovenance = \"stated conversion\"\n",
        ))
        .unwrap();
        assert_eq!(
            report.entries[0].provenance.as_deref(),
            Some("stated conversion")
        );
        assert!(!report.entries[0].provenance_verified);
        assert!(!report.downloads_started);
        assert!(report.workspace_bytes.is_none());
        let text = crate::present::render_collection(&report, false, 280);
        assert!(
            text.contains("provenance stated conversion not verified"),
            "{text}"
        );
        let absent = preview(&entry("repo_id = \"example/model\"\nrevision = \"main\"\n")).unwrap();
        assert!(absent.entries[0].provenance.is_none());
        let absent_text = crate::present::render_collection(&absent, false, 280);
        assert!(
            absent_text.contains("provenance not stated"),
            "{absent_text}"
        );
    }

    #[test]
    fn evidence_is_recorded_and_not_checked() {
        for value in ["present", "missing"] {
            let report = preview(&entry(&format!(
                "repo_id = \"example/model\"\nrevision = \"main\"\nevidence = \"{value}\"\n"
            )))
            .unwrap();
            assert_eq!(report.entries[0].evidence.as_deref(), Some(value));
            assert!(!report.entries[0].evidence_checked);
            assert!(!report.downloads_started);
            assert!(report.workspace_bytes.is_none());
            let text = crate::present::render_collection(&report, false, 220);
            assert!(
                text.contains(&format!("evidence {value} not checked")),
                "{text}"
            );
        }
        let absent = preview(&entry("repo_id = \"example/model\"\nrevision = \"main\"\n")).unwrap();
        assert!(absent.entries[0].evidence.is_none());
        let absent_text = crate::present::render_collection(&absent, false, 220);
        assert!(absent_text.contains("evidence not stated"), "{absent_text}");
    }

    #[test]
    fn an_evaluation_is_recorded_and_not_ranked() {
        let report = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nevaluation_source = \"operator\"\nevaluation_name = \"manual-review\"\nevaluation_value = \"not scored\"\n",
        ))
        .unwrap();
        let evaluation = report.entries[0].evaluation.as_ref().unwrap();
        assert_eq!(evaluation.source, "operator");
        assert_eq!(evaluation.name, "manual-review");
        assert_eq!(evaluation.value, "not scored");
        assert!(!evaluation.ranked);
        assert!(!report.entries[0].resolved);
        assert!(!report.downloads_started);
        assert!(report.workspace_bytes.is_none());
        let text = crate::present::render_collection(&report, false, 280);
        assert!(
            text.contains("evaluation operator: manual-review = not scored not ranked"),
            "{text}"
        );
        let absent = preview(&entry("repo_id = \"example/model\"\nrevision = \"main\"\n")).unwrap();
        assert!(absent.entries[0].evaluation.is_none());
        let absent_text = crate::present::render_collection(&absent, false, 280);
        assert!(
            absent_text.contains("evaluation not attributed"),
            "{absent_text}"
        );
    }

    #[test]
    fn categories_are_recorded_and_do_not_charge_a_ceiling() {
        let absent = preview(&entry("repo_id = \"example/model\"\nrevision = \"main\"\n")).unwrap();
        assert!(absent.entries[0].categories.is_empty());
        let absent_text = crate::present::render_collection(&absent, false, 220);
        assert!(absent_text.contains("uncategorized"), "{absent_text}");
        let empty = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\ncategories = []\n",
        ))
        .unwrap();
        assert!(empty.entries[0].categories.is_empty());
        let mut names = String::new();
        for (index, category) in CATEGORIES.iter().enumerate() {
            if index > 0 {
                names.push_str(", ");
            }
            names.push('"');
            names.push_str(category);
            names.push('"');
        }
        let listed = preview(&format!(
            "schema_version = 1\nname = \"ok\"\n[[ceilings]]\ncategory = \"coding\"\nbytes = 8\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"main\"\ncategories = [{names}]\n"
        ))
        .unwrap();
        assert_eq!(listed.entries[0].categories.len(), CATEGORIES.len());
        for (got, expected) in listed.entries[0].categories.iter().zip(CATEGORIES) {
            assert_eq!(got, expected);
        }
        assert!(!listed.ceilings[0].applied);
        assert!(!listed.downloads_started);
        assert!(listed.workspace_bytes.is_none());
        let overlap = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\ncategories = [\"coding\", \"text\"]\n",
        ))
        .unwrap();
        assert_eq!(
            overlap.entries[0].categories,
            ["coding".to_string(), "text".to_string()]
        );
        let text = crate::present::render_collection(&overlap, false, 220);
        assert!(text.contains("categories coding,text"), "{text}");
    }

    #[test]
    fn a_declared_base_is_recorded_and_not_preserved() {
        let named = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"https://huggingface.co/example/base/\"\nbase_revision = \"v1\"\n",
        ))
        .unwrap();
        assert_eq!(named.entries[0].base_repo.as_deref(), Some("example/base"));
        assert_eq!(named.entries[0].base_revision.as_deref(), Some("v1"));
        assert!(!named.entries[0].base_preserved);
        assert!(!named.entries[0].resolved);
        assert!(!named.downloads_started);
        assert!(named.workspace_bytes.is_none());
        let text = crate::present::render_collection(&named, false, 220);
        assert!(
            text.contains("base example/base@v1 not preserved"),
            "{text}"
        );
        let open = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/model\"\n",
        ))
        .unwrap();
        assert_eq!(open.entries[0].base_repo.as_deref(), Some("example/model"));
        assert!(open.entries[0].base_revision.is_none());
        assert!(!open.entries[0].base_preserved);
        let open_text = crate::present::render_collection(&open, false, 220);
        assert!(
            open_text.contains("base example/model revision not established"),
            "{open_text}"
        );
        let earlier = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/model\"\nbase_revision = \"v1\"\n",
        ))
        .unwrap();
        assert_eq!(earlier.entries[0].base_revision.as_deref(), Some("v1"));
        assert!(!earlier.entries[0].base_preserved);
        assert!(named.shared_bases.is_empty());
    }

    #[test]
    fn a_repeated_base_is_listed_and_not_deduplicated() {
        let one = preview(&format!(
            "{}\n{}",
            entry("repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v1\"\n"),
            "[[entries]]\nrepo_id = \"example/other\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v1\"\n"
        ))
        .unwrap();
        assert_eq!(one.entries.len(), 2);
        assert_eq!(one.shared_bases.len(), 1);
        assert_eq!(one.shared_bases[0].base_repo, "example/base");
        assert_eq!(one.shared_bases[0].base_revision, "v1");
        assert_eq!(one.shared_bases[0].entry_count, 2);
        assert!(!one.shared_bases[0].deduplicated);
        assert!(!one.downloads_started);
        assert!(one.workspace_bytes.is_none());
        let text = crate::present::render_collection(&one, false, 220);
        assert!(
            text.contains("example/base@v1  2 entries  not deduplicated"),
            "{text}"
        );
        let split = preview(&format!(
            "{}\n[[entries]]\nrepo_id = \"example/other\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v2\"\n",
            entry("repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v1\"\n")
        ))
        .unwrap();
        assert!(split.shared_bases.is_empty());
        assert_eq!(split.entries.len(), 2);
        let open = preview(&format!(
            "{}\n[[entries]]\nrepo_id = \"example/other\"\nrevision = \"main\"\nbase_repo = \"example/base\"\n",
            entry("repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/base\"\n")
        ))
        .unwrap();
        assert!(open.shared_bases.is_empty());
        let ordered = preview(&format!(
            "{}\n[[entries]]\nrepo_id = \"example/other\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v1\"\n[[entries]]\nrepo_id = \"example/third\"\nrevision = \"main\"\nbase_repo = \"example/later\"\nbase_revision = \"v9\"\n[[entries]]\nrepo_id = \"example/fourth\"\nrevision = \"main\"\nbase_repo = \"example/later\"\nbase_revision = \"v9\"\n",
            entry("repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v1\"\n")
        ))
        .unwrap();
        assert_eq!(ordered.entries.len(), 4);
        assert_eq!(ordered.shared_bases.len(), 2);
        assert_eq!(ordered.shared_bases[0].base_repo, "example/base");
        assert_eq!(ordered.shared_bases[1].base_repo, "example/later");
        assert!(!ordered.shared_bases[1].deduplicated);
        let alone = preview(&entry(
            "repo_id = \"example/model\"\nrevision = \"main\"\nbase_repo = \"example/base\"\nbase_revision = \"v1\"\n",
        ))
        .unwrap();
        assert!(alone.shared_bases.is_empty());
    }

    #[test]
    fn a_ceiling_is_recorded_and_not_applied() {
        let absent = preview(&listed("")).unwrap();
        assert!(absent.ceilings.is_empty());
        let absent_text = crate::present::render_collection(&absent, false, 80);
        assert!(absent_text.contains("ceilings  0"), "{absent_text}");
        let zero = preview(&listed("[[ceilings]]\ncategory = \"text\"\nbytes = 0\n")).unwrap();
        assert_eq!(zero.ceilings[0].bytes, 0);
        assert!(!zero.ceilings[0].applied);
        let mut body = String::new();
        for category in CATEGORIES {
            body.push_str(&format!(
                "[[ceilings]]\ncategory = \"{category}\"\nbytes = 8\n"
            ));
        }
        let report = preview(&listed(&body)).unwrap();
        assert_eq!(report.ceilings.len(), CATEGORIES.len());
        for (ceiling, category) in report.ceilings.iter().zip(CATEGORIES) {
            assert_eq!(ceiling.category, *category);
            assert_eq!(ceiling.bytes, 8);
            assert!(!ceiling.applied);
        }
        assert!(!report.transfer_authorized);
        assert!(report.workspace_bytes.is_none());
        assert!(!report.downloads_started);
        let text = crate::present::render_collection(&report, false, 80);
        assert!(text.contains("coding  8 bytes  not applied"), "{text}");
        assert!(text.contains("not applied"), "{text}");
    }

    fn entries(count: usize) -> String {
        let mut text = String::from("schema_version = 1\nname = \"ok\"\n");
        for index in 0..count {
            text.push_str(&format!(
                "[[entries]]\nrepo_id = \"example/model{index}\"\nrevision = \"main\"\n"
            ));
        }
        text
    }

    fn entry(body: &str) -> String {
        format!("schema_version = 1\nname = \"ok\"\n[[entries]]\n{body}")
    }

    #[test]
    fn the_command_previews_the_file_and_leaves_it_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("collection.toml");
        let body = include_str!("../examples/collection.toml");
        std::fs::write(&path, body).unwrap();
        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "preview",
            "--file",
            path.to_str().unwrap(),
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("preview is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "preview");
        assert_eq!(value["transfer_authorized"], false);
        assert_eq!(value["network_contact"], false);
        assert_eq!(value["vault_mutated"], false);
        assert_eq!(value["downloads_started"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(value["entries"][0]["resolved"], false);
        assert_eq!(value["entries"][0]["representation"], "original-required");
        assert!(
            value["entries"][0]["categories"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(value["entries"][0]["base_repo"].is_null());
        assert!(value["entries"][0]["base_revision"].is_null());
        assert_eq!(value["entries"][0]["base_preserved"], false);
        assert_eq!(value["entries"][1]["base_repo"], "example/model");
        assert_eq!(
            value["entries"][1]["base_revision"],
            "0123456789abcdef0123456789abcdef01234567"
        );
        assert_eq!(value["entries"][1]["base_preserved"], false);
        assert_eq!(value["entries"][1]["categories"][0], "coding");
        assert_eq!(value["entries"][1]["categories"][1], "text");
        assert!(value["entries"][0]["evaluation"].is_null());
        assert_eq!(value["entries"][1]["evaluation"]["source"], "operator");
        assert_eq!(value["entries"][1]["evaluation"]["name"], "manual-review");
        assert_eq!(value["entries"][1]["evaluation"]["value"], "not scored");
        assert_eq!(value["entries"][1]["evaluation"]["ranked"], false);
        assert!(value["entries"][0]["evidence"].is_null());
        assert_eq!(value["entries"][0]["evidence_checked"], false);
        assert_eq!(value["entries"][1]["evidence"], "missing");
        assert_eq!(value["entries"][1]["evidence_checked"], false);
        assert!(value["entries"][0]["provenance"].is_null());
        assert_eq!(value["entries"][0]["provenance_verified"], false);
        assert_eq!(value["entries"][1]["provenance"], "stated conversion");
        assert_eq!(value["entries"][1]["provenance_verified"], false);
        assert_eq!(value["ceilings"][0]["applied"], false);
        assert_eq!(value["entries"][1]["resolved"], false);
        assert!(value["shared_bases"].as_array().unwrap().is_empty());
        assert_eq!(value["ceilings"][0]["category"], "coding");
        assert_eq!(value["ceilings"][0]["bytes"], 500_000_000_000_u64);
        assert_eq!(value["ceilings"][0]["applied"], false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);

        let text = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "preview",
            "--file",
            path.to_str().unwrap(),
        ])
        .unwrap();
        let output = crate::cli::execute_in(
            text,
            crate::cli::View {
                text: true,
                ..crate::cli::View::piped()
            },
        )
        .unwrap();
        let crate::cli::CommandOutput::Text { body, ok } = output else {
            panic!("text preview");
        };
        assert!(ok);
        assert!(body.contains("preview"), "{body}");
        assert!(
            body.lines().all(|line| line.chars().count() <= 80),
            "{body}"
        );

        let bad = dir.path().join("bad.toml");
        std::fs::write(&bad, "schema_version = 1\nname = 1\n").unwrap();
        let refused = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "preview",
            "--file",
            bad.to_str().unwrap(),
        ])
        .unwrap();
        let error = crate::cli::execute_in(refused, crate::cli::View::piped()).unwrap_err();
        assert_eq!(error.code, "invalid_collection");
        let rendered = crate::present::render_collection(
            &preview(include_str!("../examples/collection.toml")).unwrap(),
            true,
            80,
        );
        assert!(rendered.contains("offline coding"), "{rendered}");
        let unsupported = crate::present::render_collection(&preview("").unwrap(), false, 40);
        assert!(unsupported.contains("unsupported"), "{unsupported}");
        assert!(
            unsupported.lines().all(|line| line.chars().count() <= 40),
            "{unsupported}"
        );
    }

    fn ready() -> (tempfile::TempDir, crate::Config, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let config_path = root.join("config.toml");
        std::fs::write(&config_path, include_str!("../examples/config.toml")).unwrap();
        let config = crate::vault::locate(
            &crate::Config::parse(&std::fs::read_to_string(&config_path).unwrap()).unwrap(),
            &config_path,
        )
        .unwrap();
        crate::vault::initialize(&config).unwrap();
        (dir, config, config_path)
    }

    fn rows(config: &crate::Config, table: &str) -> i64 {
        let connection =
            rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3")).unwrap();
        connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn store_writes_the_list_and_show_reads_it_without_applying_it() {
        let (_dir, config, config_path) = ready();
        let before = [
            "vault",
            "volumes",
            "proposals",
            "custody",
            "grants",
            "replicas",
            "period_charges",
        ]
        .map(|table| rows(&config, table));
        let body = include_str!("../examples/collection.toml");
        let path = config_path.parent().unwrap().join("collection.toml");
        std::fs::write(&path, body).unwrap();
        let stored = store(&config, body).unwrap();
        assert_eq!(stored.action, "stored");
        assert!(stored.vault_mutated);
        assert!(!stored.replaced);
        assert!(!stored.transfer_authorized);
        assert!(!stored.network_contact);
        assert!(!stored.downloads_started);
        assert!(stored.workspace_bytes.is_none());
        assert!(!stored.entries[0].resolved);
        assert!(!stored.entries[1].provenance_verified);
        assert!(!stored.ceilings[0].applied);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        for (table, count) in [
            "vault",
            "volumes",
            "proposals",
            "custody",
            "grants",
            "replicas",
            "period_charges",
        ]
        .into_iter()
        .zip(before)
        {
            assert_eq!(rows(&config, table), count, "{table}");
        }

        let shown = show(&config, "offline coding").unwrap();
        assert_eq!(shown.action, "show");
        assert!(!shown.vault_mutated);
        assert!(!shown.replaced);
        assert_eq!(shown.replica.as_deref(), Some("backup"));
        assert_eq!(shown.entries.len(), 2);
        assert!(shown.entries[0].provenance.is_none());
        assert!(!shown.entries[0].provenance_verified);
        assert!(shown.entries[0].evidence.is_none());
        assert!(!shown.entries[0].evidence_checked);
        assert!(shown.entries[0].evaluation.is_none());
        assert!(!shown.entries[0].base_preserved);
        assert_eq!(
            shown.entries[1].provenance.as_deref(),
            Some("stated conversion")
        );
        assert!(!shown.entries[1].provenance_verified);
        assert_eq!(shown.entries[1].evidence.as_deref(), Some("missing"));
        assert!(!shown.entries[1].evidence_checked);
        assert!(!shown.entries[1].evaluation.as_ref().unwrap().ranked);
        assert_eq!(
            shown.entries[1].categories,
            vec!["coding".to_string(), "text".to_string()]
        );
        assert!(!shown.entries[1].base_preserved);
        assert!(!shown.ceilings[0].applied);
        assert!(!shown.downloads_started);
        assert!(shown.workspace_bytes.is_none());
        assert!(shown.shared_bases.is_empty());

        let shared = "\
schema_version = 1
name = \"shared\"
[[entries]]
repo_id = \"example/one\"
revision = \"main\"
base_repo = \"example/base\"
base_revision = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"
[[entries]]
repo_id = \"example/two\"
revision = \"main\"
base_repo = \"example/base\"
base_revision = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"
";
        let second = store(&config, shared).unwrap();
        assert!(!second.replaced);
        let group = show(&config, "shared").unwrap();
        assert_eq!(group.shared_bases.len(), 1);
        assert_eq!(group.shared_bases[0].entry_count, 2);
        assert!(!group.shared_bases[0].deduplicated);
        assert_eq!(show(&config, "offline coding").unwrap().entries.len(), 2);

        let replacement = "schema_version = 1\nname = \"offline coding\"\nentries = []\n";
        let again = store(&config, replacement).unwrap();
        assert!(again.replaced);
        assert!(again.entries.is_empty());
        assert!(show(&config, "offline coding").unwrap().entries.is_empty());
        assert_eq!(show(&config, "shared").unwrap().entries.len(), 2);
        assert_eq!(rows(&config, "custody"), before[3]);

        let previewed = preview(body).unwrap();
        assert_eq!(previewed.action, "preview");
        assert!(!previewed.vault_mutated);
        assert!(!previewed.replaced);

        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "store",
            "--config",
            config_path.to_str().unwrap(),
            "--file",
            path.to_str().unwrap(),
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("store is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "stored");
        assert_eq!(value["replaced"], true);
        assert_eq!(value["vault_mutated"], true);
        assert_eq!(value["transfer_authorized"], false);
        assert_eq!(value["downloads_started"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(value["entries"][1]["provenance_verified"], false);
        assert_eq!(value["ceilings"][0]["applied"], false);
        assert_eq!(value["schema_version"], 1);

        let text = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "show",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "offline coding",
        ])
        .unwrap();
        let output = crate::cli::execute_in(
            text,
            crate::cli::View {
                text: true,
                ..crate::cli::View::piped()
            },
        )
        .unwrap();
        let crate::cli::CommandOutput::Text {
            body: shown_text,
            ok,
        } = output
        else {
            panic!("text show");
        };
        assert!(ok);
        assert!(shown_text.contains("shown"), "{shown_text}");
        assert!(
            shown_text.contains("this list is not resolved or downloaded"),
            "{shown_text}"
        );
        assert!(
            shown_text.lines().all(|line| line.chars().count() <= 80),
            "{shown_text}"
        );
        let stored_text = crate::present::render_collection(&again, false, 80);
        assert!(stored_text.contains("replaced  yes"), "{stored_text}");
        assert!(
            stored_text.contains("this list is not resolved or downloaded"),
            "{stored_text}"
        );
        let first_text = crate::present::render_collection(&stored, false, 80);
        assert!(first_text.contains("replaced  no"), "{first_text}");

        let unsupported = store(&config, "schema_version = 2\n").unwrap();
        assert!(!unsupported.supported);
        assert_eq!(unsupported.action, "store");
        assert!(!unsupported.vault_mutated);
        let unsupported_text = crate::present::render_collection(&unsupported, false, 80);
        assert!(
            unsupported_text.contains("this schema is not stored"),
            "{unsupported_text}"
        );

        let empty = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(empty.path()).unwrap();
        std::fs::create_dir_all(root.join("catalog")).unwrap();
        std::fs::create_dir_all(root.join("models")).unwrap();
        let missing = crate::Config::default_for(root.join("catalog"), root.join("models"));
        assert_eq!(
            store(&missing, body).unwrap_err().code,
            "vault_not_initialized"
        );
        assert!(!root.join("catalog").join("catalog.sqlite3").exists());
        assert_eq!(
            show(&missing, "offline coding").unwrap_err().code,
            "vault_not_initialized"
        );
        assert_eq!(show(&config, "").unwrap_err().code, "invalid_collection");
        assert_eq!(
            show(&config, "missing").unwrap_err().code,
            "collection_not_stored"
        );

        let mut overflow =
            preview(&listed("[[ceilings]]\ncategory = \"coding\"\nbytes = 1\n")).unwrap();
        overflow.ceilings[0].bytes = u64::MAX;
        assert_eq!(
            crate::vault::write_collection(&config, &overflow)
                .unwrap_err()
                .code,
            "catalog_failed"
        );
        assert_eq!(show(&config, "offline coding").unwrap().entries.len(), 2);
        assert_eq!(show(&config, "shared").unwrap().entries.len(), 2);
    }

    #[test]
    fn an_old_catalog_gains_collection_tables_when_a_list_is_stored() {
        let (_dir, config, _) = ready();
        let path = config.catalog_path.join("catalog.sqlite3");
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "DROP TABLE collection_entry_categories;
                 DROP TABLE collection_entries;
                 DROP TABLE collection_ceilings;
                 DROP TABLE collections;
                 PRAGMA user_version=6;",
            )
            .unwrap();
        drop(connection);
        let stored = store(&config, &one("example/model", "main", "pinned")).unwrap();
        assert_eq!(stored.action, "stored");
        assert_eq!(show(&config, "offline coding").unwrap().entries.len(), 1);
        let connection = rusqlite::Connection::open(&path).unwrap();
        let version: u32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 11);
        let entries: i64 = connection
            .query_row("SELECT COUNT(*) FROM collection_entries", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(entries, 1);
    }

    #[test]
    fn list_pages_stored_names_in_name_order_and_does_not_rank_them() {
        let (_dir, config, config_path) = ready();
        let empty = list(&config, None, 20).unwrap();
        assert!(empty.collections.is_empty());
        assert!(empty.next_after.is_none());
        assert!(!empty.ranked);
        assert!(!empty.vault_mutated);
        assert!(empty.workspace_bytes.is_none());
        let none = crate::present::render_collection_list(&empty, false, 80);
        assert!(none.contains("none"), "{none}");
        assert!(none.contains("collection store"), "{none}");

        store(&config, "schema_version = 1\nname = \"b-list\"\nreplica = \"backup\"\n[[entries]]\nrepo_id = \"example/b\"\nrevision = \"main\"\n").unwrap();
        store(
            &config,
            "schema_version = 1\nname = \"a-list\"\nentries = []\n",
        )
        .unwrap();
        store(
            &config,
            "schema_version = 1\nname = \"c-list\"\n[[entries]]\nrepo_id = \"example/c1\"\nrevision = \"main\"\n[[entries]]\nrepo_id = \"example/c2\"\nrevision = \"main\"\n",
        )
        .unwrap();
        let page = list(&config, None, 2).unwrap();
        assert_eq!(page.action, "list");
        assert!(!page.ranked);
        assert!(!page.transfer_authorized);
        assert!(!page.downloads_started);
        assert_eq!(page.collections.len(), 2);
        assert_eq!(page.collections[0].name, "a-list");
        assert!(page.collections[0].replica.is_none());
        assert_eq!(page.collections[0].entry_count, 0);
        assert_eq!(page.collections[1].name, "b-list");
        assert_eq!(page.collections[1].replica.as_deref(), Some("backup"));
        assert_eq!(page.collections[1].entry_count, 1);
        assert_eq!(page.next_after.as_deref(), Some("b-list"));
        let text = crate::present::render_collection_list(&page, false, 160);
        assert!(text.contains("not ranked"), "{text}");
        assert!(text.contains("no replica"), "{text}");
        assert!(text.contains("after"), "{text}");

        let rest = list(&config, page.next_after.as_deref(), 2).unwrap();
        assert_eq!(rest.collections.len(), 1);
        assert_eq!(rest.collections[0].name, "c-list");
        assert_eq!(rest.collections[0].entry_count, 2);
        assert!(rest.next_after.is_none());
        assert_eq!(rows(&config, "custody"), 0);

        assert_eq!(
            list(&config, None, 0).unwrap_err().code,
            "invalid_collection"
        );
        assert_eq!(
            list(&config, None, 101).unwrap_err().code,
            "invalid_collection"
        );
        assert_eq!(
            list(&config, Some(""), 20).unwrap_err().code,
            "invalid_collection"
        );

        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "list",
            "--config",
            config_path.to_str().unwrap(),
            "--limit",
            "1",
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("list is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "list");
        assert_eq!(value["ranked"], false);
        assert_eq!(value["vault_mutated"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(value["collections"][0]["name"], "a-list");
        assert_eq!(value["next_after"], "a-list");

        let text_command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "list",
            "--config",
            config_path.to_str().unwrap(),
        ])
        .unwrap();
        let output = crate::cli::execute_in(
            text_command,
            crate::cli::View {
                text: true,
                ..crate::cli::View::piped()
            },
        )
        .unwrap();
        let crate::cli::CommandOutput::Text { body, ok } = output else {
            panic!("text list");
        };
        assert!(ok);
        assert!(body.contains("listed"), "{body}");
        assert!(
            body.lines().all(|line| line.chars().count() <= 80),
            "{body}"
        );

        let unready = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(unready.path()).unwrap();
        std::fs::create_dir_all(root.join("catalog")).unwrap();
        std::fs::create_dir_all(root.join("models")).unwrap();
        let missing = crate::Config::default_for(root.join("catalog"), root.join("models"));
        assert_eq!(
            list(&missing, None, 20).unwrap_err().code,
            "vault_not_initialized"
        );
    }

    #[test]
    fn remove_deletes_one_stored_list_and_keeps_archived_revisions() {
        let (_dir, config, config_path) = ready();
        let before = [
            "vault",
            "volumes",
            "proposals",
            "custody",
            "grants",
            "replicas",
            "period_charges",
        ]
        .map(|table| rows(&config, table));
        store(&config, include_str!("../examples/collection.toml")).unwrap();
        store(
            &config,
            "schema_version = 1\nname = \"kept\"\n[[entries]]\nrepo_id = \"example/kept\"\nrevision = \"main\"\n",
        )
        .unwrap();
        let removed = remove(&config, "offline coding").unwrap();
        assert_eq!(removed.action, "removed");
        assert!(removed.vault_mutated);
        assert!(!removed.replaced);
        assert!(!removed.transfer_authorized);
        assert!(!removed.network_contact);
        assert!(!removed.downloads_started);
        assert!(removed.workspace_bytes.is_none());
        assert_eq!(removed.name, "offline coding");
        assert_eq!(removed.replica.as_deref(), Some("backup"));
        assert_eq!(removed.entries.len(), 2);
        assert!(!removed.entries[0].resolved);
        assert!(!removed.entries[1].base_preserved);
        assert!(!removed.entries[1].evidence_checked);
        assert!(!removed.entries[1].provenance_verified);
        assert!(!removed.entries[1].evaluation.as_ref().unwrap().ranked);
        assert!(!removed.ceilings[0].applied);
        assert!(removed.shared_bases.iter().all(|base| !base.deduplicated));
        assert_eq!(rows(&config, "collections"), 1);
        assert_eq!(rows(&config, "collection_entries"), 1);
        assert_eq!(rows(&config, "collection_ceilings"), 0);
        assert_eq!(rows(&config, "collection_entry_categories"), 0);
        for (table, count) in [
            "vault",
            "volumes",
            "proposals",
            "custody",
            "grants",
            "replicas",
            "period_charges",
        ]
        .into_iter()
        .zip(before)
        {
            assert_eq!(rows(&config, table), count, "{table}");
        }
        let version: i64 = rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3"))
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 11);
        assert_eq!(show(&config, "kept").unwrap().entries.len(), 1);
        assert_eq!(
            show(&config, "offline coding").unwrap_err().code,
            "collection_not_stored"
        );
        assert_eq!(
            remove(&config, "offline coding").unwrap_err().code,
            "collection_not_stored"
        );
        assert_eq!(rows(&config, "collections"), 1);
        assert_eq!(remove(&config, "").unwrap_err().code, "invalid_collection");
        assert_eq!(
            remove(&config, &"x".repeat(81)).unwrap_err().code,
            "invalid_collection"
        );
        assert_eq!(rows(&config, "collections"), 1);
        let text = crate::present::render_collection(&removed, true, 80);
        assert!(text.contains("removed"), "{text}");
        assert!(text.contains("archived revisions stay"), "{text}");
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{text}"
        );

        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "remove",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "kept",
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("remove is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "removed");
        assert_eq!(value["vault_mutated"], true);
        assert_eq!(value["replaced"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(value["entries"][0]["resolved"], false);
        assert_eq!(rows(&config, "collections"), 0);
        assert_eq!(rows(&config, "custody"), before[3]);

        let unready = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(unready.path()).unwrap();
        std::fs::create_dir_all(root.join("catalog")).unwrap();
        std::fs::create_dir_all(root.join("models")).unwrap();
        let missing = crate::Config::default_for(root.join("catalog"), root.join("models"));
        assert_eq!(
            remove(&missing, "kept").unwrap_err().code,
            "vault_not_initialized"
        );
        assert!(!root.join("catalog").join("catalog.sqlite3").exists());
    }

    #[test]
    fn custody_counts_exact_rows_and_does_not_hash_or_resolve() {
        let (_dir, config, config_path) = ready();
        let pin = "0123456789abcdef0123456789abcdef01234567";
        let other_pin = "fedcba9876543210fedcba9876543210fedcba98";
        let letters = "g".repeat(40);
        let upper = "A".repeat(40);
        store(
            &config,
            &format!(
                "schema_version = 1\nname = \"offline coding\"\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"{pin}\"\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"main\"\n[[entries]]\nrepo_id = \"example/other\"\nrevision = \"{pin}\"\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"{letters}\"\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"{upper}\"\n"
            ),
        )
        .unwrap();
        store(
            &config,
            "schema_version = 1\nname = \"empty\"\nentries = []\n",
        )
        .unwrap();
        let agreed = "a".repeat(40);
        let split = "b".repeat(40);
        store(
            &config,
            &format!(
                "schema_version = 1\nname = \"sized\"\n[[entries]]\nrepo_id = \"example/sized\"\nrevision = \"{agreed}\"\n[[entries]]\nrepo_id = \"example/sized\"\nrevision = \"{split}\"\n[[entries]]\nrepo_id = \"example/child\"\nrevision = \"child\"\nbase_repo = \"example/sized\"\nbase_revision = \"{agreed}\"\n"
            ),
        )
        .unwrap();
        let connection =
            rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3")).unwrap();
        for (plan, revision, provenance) in [
            ("a".repeat(64), pin, "upstream-verified (ranged https)"),
            ("b".repeat(64), pin, "local-baseline"),
            ("c".repeat(64), pin, "upstream-verified (ranged https)"),
            ("d".repeat(64), other_pin, "local-baseline"),
        ] {
            connection
                .execute(
                    "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/model', ?2, ?3, 'models', 'model', '{}')",
                    rusqlite::params![plan, revision, provenance],
                )
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/other', ?2, 'local-baseline', 'models', 'model', '{}')",
                rusqlite::params!["j".repeat(64), pin],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO replicas (plan_id, volume_label, relative_dir, manifest) VALUES (?1, 'models', 'other', '{}')",
                rusqlite::params!["e".repeat(64)],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO replicas (plan_id, volume_label, relative_dir, manifest) VALUES (?1, 'spare', 'copy', '{}')",
                rusqlite::params!["a".repeat(64)],
            )
            .unwrap();
        let same = r#"[{"path":"weights.safetensors","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size_bytes":100},{"path":"card.md","sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","size_bytes":20}]"#;
        for (plan, revision, manifest) in [
            ("f".repeat(64), agreed.clone(), same),
            ("g".repeat(64), agreed.clone(), same),
            ("h".repeat(64), split.clone(), r#"[{"size_bytes":10}]"#),
            ("i".repeat(64), split.clone(), r#"[{"size_bytes":11}]"#),
        ] {
            connection
                .execute(
                    "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/sized', ?2, 'upstream-verified (ranged https)', 'models', 'model', ?3)",
                    rusqlite::params![plan, revision, manifest],
                )
                .unwrap();
        }
        drop(connection);
        let before = rows(&config, "custody");
        let replicas_before = rows(&config, "replicas");
        let noted = custody(&config, "offline coding").unwrap();
        assert_eq!(noted.action, "custody");
        assert_eq!(noted.name, "offline coding");
        assert!(!noted.resolved);
        assert!(!noted.provenance_verified);
        assert!(!noted.evidence_checked);
        assert!(!noted.ranked);
        assert!(!noted.transfer_authorized);
        assert!(!noted.network_contact);
        assert!(!noted.vault_mutated);
        assert!(!noted.downloads_started);
        assert!(noted.workspace_bytes.is_none());
        assert_eq!(noted.entries.len(), 5);
        assert_eq!(noted.entries[0].revision_shape, "commit");
        assert_eq!(noted.entries[0].measured_bytes, None);
        assert_eq!(noted.entries[0].custody_rows, 3);
        assert_eq!(
            noted.entries[0].plan_ids,
            vec!["a".repeat(64), "b".repeat(64), "c".repeat(64)]
        );
        assert_eq!(
            noted.entries[0].provenances,
            vec![
                "upstream-verified (ranged https)".to_string(),
                "local-baseline".to_string()
            ]
        );
        assert_eq!(noted.entries[1].revision, "main");
        assert_eq!(noted.entries[1].revision_shape, "name");
        assert_eq!(noted.entries[1].measured_bytes, None);
        assert_eq!(noted.entries[1].custody_rows, 0);
        assert_eq!(
            noted.entries[1].blocks,
            vec!["no sealed copy", "retirement is not approved"]
        );
        assert!(noted.entries[1].plan_ids.is_empty());
        assert!(noted.entries[1].provenances.is_empty());
        assert_eq!(noted.entries[2].repo_id, "example/other");
        assert_eq!(noted.entries[2].revision_shape, "commit");
        assert_eq!(noted.entries[2].custody_rows, 1);
        assert_eq!(
            noted.entries[2].blocks,
            vec!["last sealed copy", "retirement is not approved"]
        );
        assert_eq!(noted.entries[3].revision_shape, "name");
        assert_eq!(noted.entries[4].revision_shape, "name");
        assert_eq!(rows(&config, "custody"), before);
        assert_eq!(rows(&config, "replicas"), replicas_before);
        assert_eq!(replicas_before, 2);
        let wide = crate::present::render_collection_custody(&noted, false, 220);
        assert!(wide.contains("noted"), "{wide}");
        assert!(wide.contains("custody 3"), "{wide}");
        assert!(
            wide.contains("upstream-verified (ranged https), local-baseline"),
            "{wide}"
        );
        assert!(
            wide.contains(
                "main  name  custody not recorded  measured not recorded  not rehashed  not charged"
            ),
            "{wide}"
        );
        assert!(
            wide.contains(&format!("{pin}  commit  custody 3")),
            "{wide}"
        );
        assert!(wide.contains("measured unavailable"), "{wide}");
        assert!(wide.contains("not charged"), "{wide}");
        assert!(
            wide.contains(&format!(
                "{}  models  measured unavailable  replicas 1  not dropped",
                "a".repeat(64)
            )),
            "{wide}"
        );
        assert_eq!(noted.entries[0].plans[0].volume_label, "models");
        assert!(noted.entries[0].plans[0].measured_bytes.is_none());
        assert_eq!(noted.entries[0].plans[0].replica_rows, 1);
        assert_eq!(noted.entries[0].plans[1].replica_rows, 0);
        assert_eq!(noted.entries[0].dependents, 0);
        assert!(!noted.entries[0].retired);
        assert_eq!(noted.entries[0].blocks, vec!["retirement is not approved"]);
        assert_eq!(noted.entries[0].plans.len(), 3);
        assert!(!wide.contains(&"e".repeat(64)), "{wide}");
        assert!(
            wide.contains("blocked  last sealed copy, retirement is not approved"),
            "{wide}"
        );
        assert!(
            wide.contains("blocked  no sealed copy, retirement is not approved"),
            "{wide}"
        );
        let sized = custody(&config, "sized").unwrap();
        assert_eq!(sized.entries[0].measured_bytes, Some(120));
        assert_eq!(sized.entries[0].custody_rows, 2);
        assert_eq!(
            sized.entries[0].plan_ids,
            vec!["f".repeat(64), "g".repeat(64)]
        );
        assert_eq!(sized.entries[0].plans[0].measured_bytes, Some(120));
        assert_eq!(sized.entries[0].plans[1].measured_bytes, Some(120));
        assert_eq!(sized.entries[0].dependents, 1);
        assert!(!sized.entries[0].retired);
        assert_eq!(
            sized.entries[0].blocks,
            vec!["declared dependents", "retirement is not approved"]
        );
        assert_eq!(sized.entries[1].plans[0].measured_bytes, Some(10));
        assert_eq!(sized.entries[1].plans[1].measured_bytes, Some(11));
        assert_eq!(sized.entries[1].dependents, 0);
        assert_eq!(sized.entries[1].blocks, vec!["retirement is not approved"]);
        assert_eq!(sized.entries[2].custody_rows, 0);
        assert_eq!(sized.entries[2].dependents, 0);
        assert_eq!(sized.entries[0].revision_shape, "commit");
        assert_eq!(sized.entries[1].measured_bytes, None);
        assert_eq!(sized.entries[1].custody_rows, 2);
        assert!(!sized.vault_mutated);
        let sized_text = crate::present::render_collection_custody(&sized, false, 220);
        assert!(sized_text.contains("measured 120"), "{sized_text}");
        assert!(
            sized_text.contains("blocked  declared dependents, retirement is not approved"),
            "{sized_text}"
        );
        assert!(
            sized_text.contains("dependents  0  not retired"),
            "{sized_text}"
        );
        assert!(
            sized_text.contains(&format!(
                "{}  models  measured 120  replicas 0  not dropped",
                "f".repeat(64)
            )),
            "{sized_text}"
        );
        assert!(sized_text.contains("measured 10"), "{sized_text}");
        assert!(sized_text.contains("measured 11"), "{sized_text}");
        assert!(sized_text.contains("measured unavailable"), "{sized_text}");
        assert!(sized_text.contains("not charged"), "{sized_text}");
        assert_eq!(measured_total("[]"), Some(0));
        assert_eq!(measured_total("{}"), None);
        assert_eq!(measured_total(r#"[{"size_bytes":1}]"#), Some(1));
        assert_eq!(measured_total(r#"[{"path":"weights"}]"#), None);
        assert_eq!(
            measured_total(r#"[{"size_bytes":18446744073709551615},{"size_bytes":1}]"#),
            None
        );
        assert!(wide.contains("not a fresh hash or a download"), "{wide}");
        let narrow = crate::present::render_collection_custody(&noted, true, 80);
        assert!(
            narrow.lines().all(|line| line.chars().count() <= 80),
            "{narrow}"
        );
        let empty = custody(&config, "empty").unwrap();
        assert!(empty.entries.is_empty());
        let none = crate::present::render_collection_custody(&empty, false, 80);
        assert!(none.contains("none"), "{none}");
        assert!(none.contains("not a fresh hash or a download"), "{none}");
        assert_eq!(
            custody(&config, "missing").unwrap_err().code,
            "collection_not_stored"
        );
        assert_eq!(custody(&config, "").unwrap_err().code, "invalid_collection");
        assert_eq!(rows(&config, "custody"), before);

        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "custody",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "offline coding",
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("custody is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "custody");
        assert_eq!(value["resolved"], false);
        assert_eq!(value["provenance_verified"], false);
        assert_eq!(value["evidence_checked"], false);
        assert_eq!(value["entries"][0]["custody_rows"], 3);
        assert_eq!(value["entries"][0]["plan_ids"][0], "a".repeat(64));
        assert_eq!(value["entries"][0]["plans"][0]["volume_label"], "models");
        assert!(value["entries"][0]["plans"][0]["measured_bytes"].is_null());
        assert_eq!(value["entries"][0]["plans"][0]["replica_rows"], 1);
        assert_eq!(value["entries"][0]["dependents"], 0);
        assert!(!value["entries"][0]["retired"].as_bool().unwrap());
        assert_eq!(
            value["entries"][0]["blocks"][0],
            "retirement is not approved"
        );
        assert_eq!(value["entries"][0]["plan_ids"][2], "c".repeat(64));
        assert!(
            value["entries"][1]["plan_ids"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(value["entries"][0]["revision_shape"], "commit");
        assert!(value["entries"][0]["measured_bytes"].is_null());
        assert_eq!(value["entries"][0]["charged"], false);
        assert!(value["ceilings"].as_array().unwrap().is_empty());
        assert_eq!(value["entries"][1]["custody_rows"], 0);
        assert_eq!(value["entries"][1]["revision_shape"], "name");
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(rows(&config, "custody"), before);

        let text_command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "custody",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "empty",
        ])
        .unwrap();
        let text_output = crate::cli::execute_in(
            text_command,
            crate::cli::View {
                text: true,
                ..crate::cli::View::piped()
            },
        )
        .unwrap();
        let crate::cli::CommandOutput::Text { body, ok } = text_output else {
            panic!("text custody");
        };
        assert!(ok);
        assert!(body.contains("none"), "{body}");
        assert!(
            body.lines().all(|line| line.chars().count() <= 80),
            "{body}"
        );

        let unready = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(unready.path()).unwrap();
        std::fs::create_dir_all(root.join("catalog")).unwrap();
        std::fs::create_dir_all(root.join("models")).unwrap();
        let missing = crate::Config::default_for(root.join("catalog"), root.join("models"));
        assert_eq!(
            custody(&missing, "offline coding").unwrap_err().code,
            "vault_not_initialized"
        );
        assert!(!root.join("catalog").join("catalog.sqlite3").exists());
    }

    #[test]
    fn a_ceiling_is_charged_only_when_every_named_entry_is_measured() {
        let overlap = preview(
            "schema_version = 1\nname = \"overlap\"\n[[ceilings]]\ncategory = \"coding\"\nbytes = 9\n[[ceilings]]\ncategory = \"text\"\nbytes = 8\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"main\"\ncategories = [\"coding\", \"text\"]\n",
        )
        .unwrap();
        let both = charge_ceilings(&overlap.ceilings, &overlap.entries, &[Some(9)]);
        assert_eq!(both[0].charged_bytes, Some(9));
        assert!(both[0].applied);
        assert_eq!(both[0].within_written_cap, Some(true));
        assert_eq!(both[1].charged_bytes, Some(9));
        assert_eq!(both[1].within_written_cap, Some(false));
        let partial = charge_ceilings(&overlap.ceilings, &overlap.entries, &[None]);
        assert!(partial[0].charged_bytes.is_none());
        assert!(!partial[0].applied);
        assert!(partial[0].within_written_cap.is_none());
        let overflow = preview(
            "schema_version = 1\nname = \"overflow\"\n[[ceilings]]\ncategory = \"embeddings\"\nbytes = 1\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"main\"\ncategories = [\"embeddings\"]\n[[entries]]\nrepo_id = \"example/other\"\nrevision = \"main\"\ncategories = [\"embeddings\"]\n",
        )
        .unwrap();
        let wrapped = charge_ceilings(
            &overflow.ceilings,
            &overflow.entries,
            &[Some(u64::MAX), Some(1)],
        );
        assert!(wrapped[0].charged_bytes.is_none());
        assert!(!wrapped[0].applied);
        let mismatched = charge_ceilings(&overflow.ceilings, &overflow.entries, &[]);
        assert!(!mismatched[0].applied);

        let (_dir, config, config_path) = ready();
        let coding_a = "c".repeat(40);
        let coding_b = "d".repeat(40);
        let text_gap = "e".repeat(40);
        let bare = "f".repeat(40);
        let zero = "1".repeat(40);
        let over = "2".repeat(40);
        store(
            &config,
            &format!(
                "schema_version = 1\nname = \"charged\"\n[[ceilings]]\ncategory = \"coding\"\nbytes = 1000\n[[ceilings]]\ncategory = \"text\"\nbytes = 100\n[[ceilings]]\ncategory = \"vision\"\nbytes = 10\n[[ceilings]]\ncategory = \"reference\"\nbytes = 0\n[[ceilings]]\ncategory = \"embeddings\"\nbytes = 10\n[[entries]]\nrepo_id = \"example/charge\"\nrevision = \"{coding_a}\"\ncategories = [\"coding\"]\n[[entries]]\nrepo_id = \"example/charge\"\nrevision = \"{coding_b}\"\ncategories = [\"coding\", \"text\"]\n[[entries]]\nrepo_id = \"example/charge\"\nrevision = \"{text_gap}\"\ncategories = [\"text\"]\n[[entries]]\nrepo_id = \"example/charge\"\nrevision = \"{bare}\"\n[[entries]]\nrepo_id = \"example/charge\"\nrevision = \"{zero}\"\ncategories = [\"reference\"]\n[[entries]]\nrepo_id = \"example/charge\"\nrevision = \"{over}\"\ncategories = [\"embeddings\"]\n"
            ),
        )
        .unwrap();
        let shown = show(&config, "charged").unwrap();
        assert!(shown.ceilings.iter().all(|ceiling| !ceiling.applied));
        let connection =
            rusqlite::Connection::open(config.catalog_path.join("catalog.sqlite3")).unwrap();
        let agreed = r#"[{"path":"weights.safetensors","size_bytes":100},{"path":"card.md","size_bytes":20}]"#;
        for (plan, revision, manifest) in [
            ("j".repeat(64), coding_a.clone(), agreed),
            ("k".repeat(64), coding_b.clone(), r#"[{"size_bytes":50}]"#),
            ("l".repeat(64), text_gap.clone(), "{}"),
            ("m".repeat(64), bare.clone(), r#"[{"size_bytes":7}]"#),
            ("n".repeat(64), zero.clone(), "[]"),
            ("o".repeat(64), over.clone(), r#"[{"size_bytes":11}]"#),
        ] {
            connection
                .execute(
                    "INSERT INTO custody (plan_id, repo_id, resolved_revision, provenance, volume_label, relative_dir, manifest) VALUES (?1, 'example/charge', ?2, 'upstream-verified (ranged https)', 'models', 'model', ?3)",
                    rusqlite::params![plan, revision, manifest],
                )
                .unwrap();
        }
        drop(connection);
        let before = rows(&config, "custody");
        let report = custody(&config, "charged").unwrap();
        assert!(!report.vault_mutated);
        assert!(!report.transfer_authorized);
        assert!(report.workspace_bytes.is_none());
        assert_eq!(report.ceilings.len(), 5);
        assert_eq!(report.ceilings[0].category, "coding");
        assert_eq!(report.ceilings[0].charged_bytes, Some(170));
        assert!(report.ceilings[0].applied);
        assert_eq!(report.ceilings[0].within_written_cap, Some(true));
        assert!(report.ceilings[1].charged_bytes.is_none());
        assert!(!report.ceilings[1].applied);
        assert!(report.ceilings[1].within_written_cap.is_none());
        assert_eq!(report.ceilings[2].category, "vision");
        assert!(!report.ceilings[2].applied);
        assert_eq!(report.ceilings[3].charged_bytes, Some(0));
        assert!(report.ceilings[3].applied);
        assert_eq!(report.ceilings[3].within_written_cap, Some(true));
        assert_eq!(report.ceilings[4].charged_bytes, Some(11));
        assert_eq!(report.ceilings[4].within_written_cap, Some(false));
        assert!(report.entries[0].charged);
        assert!(report.entries[1].charged);
        assert!(!report.entries[2].charged);
        assert!(!report.entries[3].charged);
        assert!(report.entries[4].charged);
        assert!(report.entries[5].charged);
        assert_eq!(report.entries[3].measured_bytes, Some(7));
        assert_eq!(rows(&config, "custody"), before);
        let text = crate::present::render_collection_custody(&report, false, 220);
        assert!(
            text.contains("coding  1000 bytes  charged 170  within the written cap"),
            "{text}"
        );
        assert!(text.contains("text  100 bytes  not charged"), "{text}");
        assert!(text.contains("vision  10 bytes  not charged"), "{text}");
        assert!(
            text.contains("reference  0 bytes  charged 0  within the written cap"),
            "{text}"
        );
        assert!(
            text.contains("embeddings  10 bytes  charged 11  over the written cap"),
            "{text}"
        );
        assert!(text.contains("not rehashed  charged"), "{text}");
        assert!(text.contains("not rehashed  not charged"), "{text}");
        assert!(
            text.lines().all(|line| line.chars().count() <= 220),
            "{text}"
        );

        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "custody",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "charged",
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("custody is json when stdout is a pipe");
        };
        assert_eq!(value["ceilings"][0]["charged_bytes"], 170);
        assert_eq!(value["ceilings"][0]["applied"], true);
        assert_eq!(value["ceilings"][0]["within_written_cap"], true);
        assert!(value["ceilings"][1]["charged_bytes"].is_null());
        assert_eq!(value["ceilings"][1]["applied"], false);
        assert!(value["ceilings"][1]["within_written_cap"].is_null());
        assert_eq!(value["ceilings"][4]["charged_bytes"], 11);
        assert_eq!(value["ceilings"][4]["within_written_cap"], false);
        assert_eq!(value["entries"][2]["charged"], false);
        assert_eq!(value["entries"][3]["measured_bytes"], 7);
        assert_eq!(value["entries"][3]["charged"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(value["vault_mutated"], false);
    }

    #[test]
    fn export_writes_schema_1_and_does_not_change_the_catalog() {
        let (_dir, config, config_path) = ready();
        let root = config_path.parent().unwrap();
        store(&config, include_str!("../examples/collection.toml")).unwrap();
        store(
            &config,
            r#"
schema_version = 1
name = "quoted"
replica = "backup"
[[ceilings]]
category = "text"
bytes = 0
[[entries]]
repo_id = "example/model"
revision = "0123456789abcdef0123456789abcdef01234567"
note = "say \"hi\" \\ path"
representation = "original-required"
categories = ["text", "coding"]
base_repo = "example/base"
base_revision = "abcdef0123456789abcdef0123456789abcdef01"
evaluation_source = "operator"
evaluation_name = "manual-review"
evaluation_value = "not scored"
evidence = "present"
provenance = "stated conversion"
[[entries]]
repo_id = "example/other"
revision = "main"
base_repo = "example/base"
base_revision = "abcdef0123456789abcdef0123456789abcdef01"
"#,
        )
        .unwrap();
        store(
            &config,
            "schema_version = 1\nname = \"empty\"\nentries = []\n",
        )
        .unwrap();
        let before = [
            "collections",
            "collection_entries",
            "collection_ceilings",
            "custody",
        ]
        .map(|table| rows(&config, table));
        let output = root.join("quoted.toml");
        let exported = export(&config, "quoted", &output).unwrap();
        assert_eq!(exported.action, "exported");
        assert_eq!(exported.path, output);
        assert!(!exported.vault_mutated);
        assert!(!exported.resolved);
        assert!(!exported.ranked);
        assert!(!exported.evidence_checked);
        assert!(!exported.provenance_verified);
        assert!(!exported.transfer_authorized);
        assert!(!exported.network_contact);
        assert!(!exported.downloads_started);
        assert!(exported.workspace_bytes.is_none());
        assert!(!output.with_file_name("quoted.toml.export-tmp").exists());
        let text = std::fs::read_to_string(&output).unwrap();
        for forbidden in [
            "resolved",
            "ranked",
            "applied",
            "deduplicated",
            "base_preserved",
            "evidence_checked",
            "provenance_verified",
            "shared_bases",
            "vault_mutated",
        ] {
            assert!(!text.contains(forbidden), "{forbidden} in {text}");
        }
        let shown = show(&config, "quoted").unwrap();
        let parsed = preview(&text).unwrap();
        assert_eq!(parsed.name, shown.name);
        assert_eq!(parsed.replica, shown.replica);
        assert_eq!(parsed.ceilings, shown.ceilings);
        assert_eq!(parsed.entries, shown.entries);
        assert_eq!(parsed.shared_bases, shown.shared_bases);
        assert!(!parsed.entries[0].resolved);
        assert!(!parsed.entries[0].evaluation.as_ref().unwrap().ranked);
        assert!(!parsed.shared_bases[0].deduplicated);
        assert_eq!(parsed.entries[0].note, "say \"hi\" \\ path");
        let example_path = root.join("example.toml");
        export(&config, "offline coding", &example_path).unwrap();
        let example = preview(&std::fs::read_to_string(&example_path).unwrap()).unwrap();
        let stored_example = show(&config, "offline coding").unwrap();
        assert_eq!(example.entries, stored_example.entries);
        assert_eq!(example.ceilings, stored_example.ceilings);
        assert_eq!(example.shared_bases, stored_example.shared_bases);
        let empty_path = root.join("empty.toml");
        export(&config, "empty", &empty_path).unwrap();
        let empty = preview(&std::fs::read_to_string(&empty_path).unwrap()).unwrap();
        assert!(empty.entries.is_empty());
        assert!(empty.replica.is_none());
        for (table, count) in [
            "collections",
            "collection_entries",
            "collection_ceilings",
            "custody",
        ]
        .into_iter()
        .zip(before)
        {
            assert_eq!(rows(&config, table), count, "{table}");
        }
        let kept = root.join("kept.toml");
        std::fs::write(&kept, "keep\n").unwrap();
        assert_eq!(
            export(&config, "quoted", &kept).unwrap_err().code,
            "output_exists"
        );
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "keep\n");
        assert!(!root.join("kept.toml.export-tmp").exists());
        assert_eq!(
            export(&config, "missing", &root.join("missing.toml"))
                .unwrap_err()
                .code,
            "collection_not_stored"
        );
        assert!(!root.join("missing.toml").exists());
        assert_eq!(
            export(&config, "", &kept).unwrap_err().code,
            "invalid_collection"
        );
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "keep\n");
        assert_eq!(
            export(&config, "quoted", Path::new("")).unwrap_err().code,
            "export_failed"
        );
        assert_eq!(
            export(&config, "quoted", &root.join("missing").join("out.toml"))
                .unwrap_err()
                .code,
            "export_failed"
        );
        assert!(!root.join("missing").exists());
        assert_eq!(
            export(&config, "quoted", root).unwrap_err().code,
            "output_exists"
        );
        let wide = crate::present::render_collection_export(&exported, false, 160);
        assert!(wide.contains("exported"), "{wide}");
        assert!(wide.contains("not resolved or downloaded"), "{wide}");
        let narrow = crate::present::render_collection_export(&exported, true, 80);
        assert!(
            narrow.lines().all(|line| line.chars().count() <= 80),
            "{narrow}"
        );

        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "export",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "empty",
            "--output",
            root.join("cli.toml").to_str().unwrap(),
        ])
        .unwrap();
        let cli = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = cli else {
            panic!("export is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "exported");
        assert_eq!(value["vault_mutated"], false);
        assert!(value["workspace_bytes"].is_null());
        assert!(root.join("cli.toml").is_file());

        let unready = tempfile::tempdir().unwrap();
        let unready_root = std::fs::canonicalize(unready.path()).unwrap();
        std::fs::create_dir_all(unready_root.join("catalog")).unwrap();
        std::fs::create_dir_all(unready_root.join("models")).unwrap();
        let missing =
            crate::Config::default_for(unready_root.join("catalog"), unready_root.join("models"));
        let unready_output = unready_root.join("out.toml");
        assert_eq!(
            export(&missing, "quoted", &unready_output)
                .unwrap_err()
                .code,
            "vault_not_initialized"
        );
        assert!(!unready_output.exists());
        assert!(
            !unready_root
                .join("catalog")
                .join("catalog.sqlite3")
                .exists()
        );
    }

    #[test]
    fn diff_compares_parsed_fields_and_does_not_change_either_side() {
        let (_dir, config, config_path) = ready();
        let root = config_path.parent().unwrap();
        let example = include_str!("../examples/collection.toml");
        store(&config, example).unwrap();
        store(
            &config,
            r#"
schema_version = 1
name = "quoted"
replica = "backup"
[[ceilings]]
category = "text"
bytes = 0
[[entries]]
repo_id = "example/model"
revision = "0123456789abcdef0123456789abcdef01234567"
note = "say \"hi\" \\ path"
representation = "original-required"
categories = ["text", "coding"]
base_repo = "example/base"
base_revision = "abcdef0123456789abcdef0123456789abcdef01"
evaluation_source = "operator"
evaluation_name = "manual-review"
evaluation_value = "not scored"
evidence = "present"
provenance = "stated conversion"
[[entries]]
repo_id = "example/other"
revision = "main"
base_repo = "example/base"
base_revision = "abcdef0123456789abcdef0123456789abcdef01"
"#,
        )
        .unwrap();
        let before = [
            "collections",
            "collection_entries",
            "collection_ceilings",
            "custody",
        ]
        .map(|table| rows(&config, table));
        let source = root.join("source.toml");
        std::fs::write(&source, example).unwrap();
        let equal = diff(&config, example).unwrap();
        assert!(equal.supported);
        assert!(equal.matches);
        assert!(equal.changed.is_empty());
        assert_eq!(equal.action, "diff");
        assert_eq!(equal.name, "offline coding");
        assert!(!equal.vault_mutated);
        assert!(!equal.resolved);
        assert!(!equal.ranked);
        assert!(!equal.evidence_checked);
        assert!(!equal.provenance_verified);
        assert!(!equal.transfer_authorized);
        assert!(!equal.network_contact);
        assert!(!equal.downloads_started);
        assert!(equal.workspace_bytes.is_none());
        assert_eq!(std::fs::read(&source).unwrap(), example.as_bytes());
        let commented = format!("# operator note\n{example}");
        assert!(diff(&config, &commented).unwrap().matches);
        let output = root.join("quoted.toml");
        export(&config, "quoted", &output).unwrap();
        let quoted = std::fs::read_to_string(&output).unwrap();
        assert!(diff(&config, &quoted).unwrap().matches);
        let replica = quoted.replace("replica = \"backup\"", "replica = \"other\"");
        let replica_diff = diff(&config, &replica).unwrap();
        assert!(!replica_diff.matches);
        assert_eq!(replica_diff.changed, ["replica"]);
        let ceilings = quoted.replace("bytes = 0", "bytes = 1");
        assert_eq!(diff(&config, &ceilings).unwrap().changed, ["ceilings"]);
        let note = quoted.replace("say \\\"hi\\\" \\\\ path", "changed");
        assert_eq!(diff(&config, &note).unwrap().changed, ["entries"]);
        let swapped = quoted.replace("repo_id = \"example/model\"", "repo_id = \"example/zzz\"");
        let moved = swapped.replacen(
            "repo_id = \"example/other\"",
            "repo_id = \"example/model\"",
            1,
        );
        let order = moved.replacen(
            "repo_id = \"example/zzz\"",
            "repo_id = \"example/other\"",
            1,
        );
        assert_eq!(diff(&config, &order).unwrap().changed, ["entries"]);
        let base = quoted.replace(
            "base_revision = \"abcdef0123456789abcdef0123456789abcdef01\"",
            "base_revision = \"0123456789abcdef0123456789abcdef01234567\"",
        );
        assert_eq!(
            diff(&config, &base).unwrap().changed,
            ["entries", "shared_bases"]
        );
        for (table, count) in [
            "collections",
            "collection_entries",
            "collection_ceilings",
            "custody",
        ]
        .into_iter()
        .zip(before)
        {
            assert_eq!(rows(&config, table), count, "{table}");
        }
        assert_eq!(std::fs::read_to_string(&output).unwrap(), quoted);
        assert_eq!(
            diff(
                &config,
                "schema_version = 1\nname = \"missing\"\nentries = []\n"
            )
            .unwrap_err()
            .code,
            "collection_not_stored"
        );
        let unsupported = diff(&config, "[1]\n").unwrap();
        assert!(!unsupported.supported);
        assert!(!unsupported.matches);
        assert!(unsupported.changed.is_empty());
        assert!(unsupported.name.is_empty());
        let wide = crate::present::render_collection_diff(&equal, false, 160);
        assert!(wide.contains("equal"), "{wide}");
        assert!(wide.contains("not a download"), "{wide}");
        let differ = crate::present::render_collection_diff(&replica_diff, false, 160);
        assert!(differ.contains("differ"), "{differ}");
        assert!(differ.contains("replica"), "{differ}");
        let skipped = crate::present::render_collection_diff(&unsupported, false, 160);
        assert!(skipped.contains("not compared"), "{skipped}");
        let narrow = crate::present::render_collection_diff(&equal, true, 80);
        assert!(
            narrow.lines().all(|line| line.chars().count() <= 80),
            "{narrow}"
        );

        let file = root.join("diff.toml");
        std::fs::write(&file, example).unwrap();
        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "diff",
            "--config",
            config_path.to_str().unwrap(),
            "--file",
            file.to_str().unwrap(),
        ])
        .unwrap();
        let cli = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = cli else {
            panic!("diff is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "diff");
        assert_eq!(value["matches"], true);
        assert_eq!(value["vault_mutated"], false);
        assert!(value["workspace_bytes"].is_null());
        assert!(value.get("ok").is_none());
        let text_command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "diff",
            "--config",
            config_path.to_str().unwrap(),
            "--file",
            file.to_str().unwrap(),
        ])
        .unwrap();
        let text_output = crate::cli::execute_in(
            text_command,
            crate::cli::View {
                text: true,
                ..crate::cli::View::piped()
            },
        )
        .unwrap();
        let crate::cli::CommandOutput::Text { body, ok } = text_output else {
            panic!("text diff");
        };
        assert!(ok);
        assert!(body.contains("equal"), "{body}");
        assert!(
            body.lines().all(|line| line.chars().count() <= 80),
            "{body}"
        );

        let unready = tempfile::tempdir().unwrap();
        let unready_root = std::fs::canonicalize(unready.path()).unwrap();
        std::fs::create_dir_all(unready_root.join("catalog")).unwrap();
        std::fs::create_dir_all(unready_root.join("models")).unwrap();
        let missing =
            crate::Config::default_for(unready_root.join("catalog"), unready_root.join("models"));
        assert_eq!(
            diff(&missing, example).unwrap_err().code,
            "vault_not_initialized"
        );
        assert_eq!(
            diff(&missing, "schema_version = 1\n").unwrap_err().code,
            "invalid_collection"
        );
        assert!(!diff(&missing, "[1]\n").unwrap().supported);
        assert!(
            !unready_root
                .join("catalog")
                .join("catalog.sqlite3")
                .exists()
        );
    }

    #[test]
    fn an_exact_text_selection_keeps_stored_order_and_does_not_rank() {
        let (_dir, config, config_path) = ready();
        store(
            &config,
            "schema_version = 1\nname = \"picked\"\n[[entries]]\nrepo_id = \"example/model\"\nrevision = \"main\"\ncategories = [\"coding\"]\nrepresentation = \"original-required\"\nevaluation_source = \"card\"\nevaluation_name = \"note\"\nevaluation_value = \"10\"\n[[entries]]\nrepo_id = \"example/other\"\nrevision = \"main\"\ncategories = [\"coding\", \"text\"]\nevaluation_source = \"card\"\nevaluation_name = \"note\"\nevaluation_value = \"2\"\n[[entries]]\nrepo_id = \"example/third\"\nrevision = \"main\"\ncategories = [\"text\"]\nevaluation_source = \"card\"\nevaluation_name = \"note\"\nevaluation_value = \"100\"\n[[entries]]\nrepo_id = \"example/bare\"\nrevision = \"main\"\n",
        )
        .unwrap();
        let before = rows(&config, "collection_entries");
        let coding = select(
            &config,
            "picked",
            "schema_version = 1\ncategory = \"coding\"\n",
        )
        .unwrap();
        assert!(coding.supported);
        assert!(!coding.ranked);
        assert!(!coding.vault_mutated);
        assert!(coding.workspace_bytes.is_none());
        assert_eq!(
            coding
                .matches
                .iter()
                .map(|entry| entry.repo_id.as_str())
                .collect::<Vec<_>>(),
            vec!["example/model", "example/other"]
        );
        assert!(coding.matches.iter().all(|entry| {
            entry
                .evaluation
                .as_ref()
                .is_none_or(|evaluation| !evaluation.ranked)
        }));
        let ten = select(
            &config,
            "picked",
            "schema_version = 1\nevaluation_value = \"10\"\n",
        )
        .unwrap();
        assert_eq!(ten.matches.len(), 1);
        assert_eq!(ten.matches[0].repo_id, "example/model");
        let hundred = select(
            &config,
            "picked",
            "schema_version = 1\nevaluation_value = \"100\"\n",
        )
        .unwrap();
        assert_eq!(hundred.matches[0].repo_id, "example/third");
        let both = select(
            &config,
            "picked",
            "schema_version = 1\ncategory = \"coding\"\nevaluation_value = \"2\"\n",
        )
        .unwrap();
        assert_eq!(both.matches.len(), 1);
        assert_eq!(both.matches[0].repo_id, "example/other");
        let none = select(
            &config,
            "picked",
            "schema_version = 1\nrepresentation = \"selected-derivative\"\n",
        )
        .unwrap();
        assert!(none.matches.is_empty());
        let text = crate::present::render_collection_selection(&coding, false, 80);
        assert!(text.contains("selected"), "{text}");
        assert!(text.contains("example/model"), "{text}");
        assert!(text.contains("not a rank"), "{text}");
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{text}"
        );
        let empty_text = crate::present::render_collection_selection(&none, false, 80);
        assert!(empty_text.contains("none"), "{empty_text}");
        assert_eq!(rows(&config, "collection_entries"), before);
        assert_eq!(show(&config, "picked").unwrap().entries.len(), 4);

        let path = config_path.parent().unwrap().join("select.toml");
        std::fs::write(&path, "schema_version = 1\nevaluation_value = \"2\"\n").unwrap();
        let command = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "collection",
            "select",
            "--config",
            config_path.to_str().unwrap(),
            "--name",
            "picked",
            "--file",
            path.to_str().unwrap(),
        ])
        .unwrap();
        let output = crate::cli::execute_in(command, crate::cli::View::piped()).unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("select is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "selected");
        assert_eq!(value["ranked"], false);
        assert_eq!(value["matches"][0]["repo_id"], "example/other");
        assert_eq!(value["matches"][0]["evaluation"]["ranked"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(value["vault_mutated"], false);

        assert_eq!(
            select(
                &config,
                "picked",
                "schema_version = 1\ncategory = \"reasoning\"\n"
            )
            .unwrap_err()
            .code,
            "invalid_selection"
        );
        assert_eq!(
            select(&config, "picked", "schema_version = 1\n")
                .unwrap_err()
                .code,
            "invalid_selection"
        );
        assert_eq!(
            select(
                &config,
                "missing",
                "schema_version = 1\ncategory = \"coding\"\n"
            )
            .unwrap_err()
            .code,
            "collection_not_stored"
        );
        let unsupported = select(&config, "picked", "[1]\n").unwrap();
        assert!(!unsupported.supported);
        assert!(unsupported.matches.is_empty());
        let unsupported_text = crate::present::render_collection_selection(&unsupported, false, 80);
        assert!(
            unsupported_text.contains("unsupported"),
            "{unsupported_text}"
        );
        assert!(
            unsupported_text.contains("this schema is not selected"),
            "{unsupported_text}"
        );
        let unready = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(unready.path()).unwrap();
        std::fs::create_dir_all(root.join("catalog")).unwrap();
        std::fs::create_dir_all(root.join("models")).unwrap();
        let missing = crate::Config::default_for(root.join("catalog"), root.join("models"));
        assert!(!select(&missing, "picked", "[1]\n").unwrap().supported);
        assert_eq!(
            select(
                &missing,
                "picked",
                "schema_version = 1\ncategory = \"nope\"\n"
            )
            .unwrap_err()
            .code,
            "invalid_selection"
        );
        assert!(!root.join("catalog").join("catalog.sqlite3").exists());
    }
}
