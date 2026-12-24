//! Opt-in inspection of a retained bundle. The manifest is a selection list,
//! never an authority for file integrity, template trust or execution.
mod gguf;
mod safetensors;
mod template_lint;

pub use safetensors::{SafetensorsFile, SafetensorsInspection, inspect_safetensors};
pub use template_lint::{TemplateFinding, lint_template_text};

use super::{check_path, is_link_or_reparse, seal};
use crate::{Result, readiness::is_gguf};
use serde::Serialize;
use std::{fs::File, path::Path};

const FILE_LIMIT: usize = 16;
const TEMPLATE_LIMIT: u64 = 2 * 1024 * 1024;

/// Bounded single-file GGUF v3 layout and chat-template inspection.
pub(crate) fn inspect_gguf_file(
    path: &Path,
    expected: u64,
) -> std::result::Result<Option<(String, String)>, &'static str> {
    let input = open(path, expected)?;
    gguf::inspect(input, expected)
}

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
    let mut template_findings = Vec::new();
    for file in bundle.files {
        let lower = file.path.to_ascii_lowercase();
        if is_gguf(&file.path) {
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
                    Ok(input) => match gguf::inspect(input, file.size_bytes) {
                        Err(reason) => classify(&mut item, Err(reason), reference),
                        Ok(None) => classify(&mut item, Ok(None), reference),
                        Ok(Some((digest, text))) => {
                            template_findings.extend(lint_template_text(&item.path, &text));
                            classify(&mut item, Ok(Some(digest)), reference);
                        }
                    },
                }
            }
            files.push(item);
        } else if (lower.ends_with(".jinja")
            || lower == "tokenizer_config.json"
            || lower.ends_with("/tokenizer_config.json"))
            && let Ok(text) =
                safetensors::read_bounded_utf8(&directory.join(&file.path), TEMPLATE_LIMIT)
        {
            template_findings.extend(lint_template_text(&file.path, &text));
        }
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
    } else if !template_findings.is_empty() {
        ("review_needed", "template_findings")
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
        template_findings,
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

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;
    use std::fs;

    fn gguf_with_template(template: &str) -> Vec<u8> {
        let mut data = b"GGUF".to_vec();
        data.extend(3_u32.to_le_bytes());
        data.extend(1_u64.to_le_bytes());
        data.extend(1_u64.to_le_bytes());
        let key = "tokenizer.chat_template";
        data.extend((key.len() as u64).to_le_bytes());
        data.extend(key.as_bytes());
        data.extend(8_u32.to_le_bytes());
        data.extend((template.len() as u64).to_le_bytes());
        data.extend(template.as_bytes());
        let name = "a";
        data.extend((name.len() as u64).to_le_bytes());
        data.extend(name.as_bytes());
        data.extend(1_u32.to_le_bytes());
        data.extend(1_u64.to_le_bytes());
        data.extend(0_u32.to_le_bytes());
        data.extend(0_u64.to_le_bytes());
        data.resize(data.len().next_multiple_of(32) + 4, 0);
        data
    }

    #[test]
    fn inspect_gguf_lints_embedded_and_sibling_templates() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let bad_bytes = gguf_with_template("{{ ''.__class__.__mro__ }}\u{202E}");
        let bad_sha = crate::integrity::hex(&sha2::Sha256::digest(&bad_bytes));
        fs::write(root.join("model.gguf"), &bad_bytes).unwrap();
        fs::write(root.join("extra.jinja"), "{{ cycler.__init__ }}").unwrap();
        let bundle = serde_json::json!({
            "schema_version": 1,
            "bundle_id": "a".repeat(64),
            "source": {
                "endpoint": "https://huggingface.co",
                "repo_type": "model",
                "repo_id": "example/gguf",
                "requested_revision": "main",
                "resolved_revision": "0123456789abcdef0123456789abcdef01234567",
                "gated": false,
                "private": false
            },
            "profile": "selected-gguf-v1",
            "rights": {"license_id": "MIT", "status": "matched", "policy_paths": []},
            "files": [
                {"path": "model.gguf", "size_bytes": bad_bytes.len(), "sha256": bad_sha},
                {"path": "extra.jinja", "size_bytes": 22, "sha256": "0".repeat(64)}
            ],
            "excluded": [],
            "dependencies": [],
            "provenance": "local-baseline"
        });
        fs::write(
            root.join(seal::BUNDLE_NAME),
            serde_json::to_vec(&bundle).unwrap(),
        )
        .unwrap();
        let report = inspect_gguf(&root, None).unwrap();
        assert_eq!(report.status, "review_needed");
        assert_eq!(report.reason, "template_findings");
        assert!(report.template_findings.len() >= 3);
        let paths: Vec<&str> = report
            .template_findings
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert!(paths.contains(&"model.gguf"));
        assert!(paths.contains(&"extra.jinja"));

        // Clean template stays inspected with zero findings.
        let clean_bytes = gguf_with_template("{% for m in messages %}{{ m.content }}{% endfor %}");
        let clean_sha = crate::integrity::hex(&sha2::Sha256::digest(&clean_bytes));
        fs::write(root.join("model.gguf"), &clean_bytes).unwrap();
        fs::write(root.join("extra.jinja"), "{{ m.content }}      ").unwrap();
        let mut clean_bundle = bundle;
        clean_bundle["files"][0]["size_bytes"] = serde_json::json!(clean_bytes.len());
        clean_bundle["files"][0]["sha256"] = serde_json::json!(clean_sha);
        fs::write(
            root.join(seal::BUNDLE_NAME),
            serde_json::to_vec(&clean_bundle).unwrap(),
        )
        .unwrap();
        let clean = inspect_gguf(&root, None).unwrap();
        assert_eq!(clean.status, "inspected");
        assert!(clean.template_findings.is_empty());
    }
}
