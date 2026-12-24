//! Opt-in inspection of a retained bundle. The manifest is a selection list,
//! never an authority for file integrity, template trust or execution.
mod gguf;
mod safetensors;
mod template_lint;

pub use safetensors::{SafetensorsFile, SafetensorsInspection, inspect_safetensors};
pub use template_lint::TemplateFinding;

use super::{check_path, is_link_or_reparse, seal};
use crate::{Result, readiness::is_gguf};
use serde::Serialize;
use std::{fs::File, path::Path};

const FILE_LIMIT: usize = 16;

#[derive(Debug, Serialize)]
pub struct GgufInspection {
    pub schema_version: u32,
    pub bundle_id: String,
    pub status: &'static str,
    pub reason: &'static str,
    pub reference_sha256: Option<String>,
    pub selected: usize,
    pub skipped: usize,
    pub files: Vec<GgufFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_findings: Vec<TemplateFinding>,
    pub integrity: &'static str,
    pub network_contact: bool,
    pub runtime_authorized: bool,
    pub transfer_authorized: bool,
    pub vault_mutated: bool,
}

#[derive(Debug, Serialize)]
pub struct GgufFile {
    pub path: String,
    pub status: &'static str,
    pub reason: &'static str,
    pub template_sha256: Option<String>,
    pub template_comparison: &'static str,
}

/// Inspect the exact GGUF paths in one published manifest. No catalog access.
/// A reference is an independently reviewed SHA-256 of raw template bytes.
pub fn inspect_gguf(directory: &Path, reference: Option<&str>) -> Result<GgufInspection> {
    if let Some(reference) = reference {
        crate::validation::validate_hex(reference, 64)?;
    }
    let bundle = seal::read_published_bundle(&directory.join(seal::BUNDLE_NAME))?;
    let mut files = Vec::new();
    for file in bundle.files.into_iter().filter(|f| is_gguf(&f.path)) {
        let mut item = GgufFile {
            path: file.path,
            status: "not_inspected",
            reason: "file_limit",
            template_sha256: None,
            template_comparison: "unavailable",
        };
        if files.len() < FILE_LIMIT {
            match open(&directory.join(&item.path), file.size_bytes) {
                Err(reason) => item.reason = reason,
                Ok(input) => classify(&mut item, gguf::inspect(input, file.size_bytes), reference),
            }
        }
        files.push(item);
    }
    let skipped = files.iter().filter(|f| f.status == "not_inspected").count();
    let (status, reason) = if files.is_empty() {
        ("not_inspected", "no_gguf")
    } else if skipped == files.len() {
        ("not_inspected", "all_skipped")
    } else if skipped != 0 {
        ("review_needed", "partial_coverage")
    } else if files.iter().any(|f| f.status == "review_needed") {
        ("review_needed", "file_findings")
    } else if files.iter().any(|f| f.status == "unsupported") {
        ("unsupported", "unsupported_files")
    } else if reference.is_some() && files.iter().all(|f| f.template_sha256.is_none()) {
        ("review_needed", "reference_without_template")
    } else {
        ("inspected", "layout_checked")
    };
    Ok(GgufInspection {
        schema_version: 1,
        bundle_id: bundle.bundle_id,
        status,
        reason,
        reference_sha256: reference.map(str::to_owned),
        selected: files.len(),
        skipped,
        files,
        integrity: "not_checked",
        template_findings: Vec::new(),
        network_contact: false,
        runtime_authorized: false,
        transfer_authorized: false,
        vault_mutated: false,
    })
}

fn open(path: &Path, expected: u64) -> std::result::Result<File, &'static str> {
    check_path(path).map_err(|_| "unsafe_path")?;
    let meta = std::fs::symlink_metadata(path).map_err(|_| "file_unavailable")?;
    if !meta.is_file() || is_link_or_reparse(&meta) {
        return Err("not_regular");
    }
    let file = File::open(path).map_err(|_| "file_unavailable")?;
    let opened = file.metadata().map_err(|_| "file_unavailable")?;
    if !opened.is_file() || opened.len() != expected {
        return Err("size_changed");
    }
    Ok(file)
}

fn classify(
    item: &mut GgufFile,
    result: std::result::Result<Option<String>, &'static str>,
    reference: Option<&str>,
) {
    match result {
        Err(reason) => {
            item.status = if reason.starts_with("unsupported_") {
                "unsupported"
            } else {
                "review_needed"
            };
            item.reason = reason;
        }
        Ok(digest) => {
            item.status = "inspected";
            item.reason = "layout_checked";
            item.template_comparison = match (digest.as_deref(), reference) {
                (None, _) => "absent",
                (Some(_), None) => "no_reference",
                (Some(a), Some(b)) if a == b => "matches",
                _ => {
                    item.status = "review_needed";
                    item.reason = "template_differs";
                    "differs"
                }
            };
            item.template_sha256 = digest;
        }
    }
}
