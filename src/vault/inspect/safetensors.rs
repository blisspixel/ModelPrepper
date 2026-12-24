//! Static offline structural auditor for Safetensors headers and templates.
//! Reads only the bounded JSON header and metadata files without mapping or
//! executing tensors. Does not check full-file hashes or authorize execution.
use super::template_lint::{TemplateFinding, lint_template_text};
use crate::vault::{check_path, is_link_or_reparse, seal};
use crate::{Error, Result};
use serde::Serialize;
use serde_json::Value;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const FILE_LIMIT: usize = 64;
const HEADER_LIMIT: u64 = 100 * 1024 * 1024;
const TEMPLATE_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct SafetensorsInspection {
    pub schema_version: u32,
    pub bundle_id: String,
    pub status: &'static str,
    pub reason: &'static str,
    pub selected: usize,
    pub skipped: usize,
    pub files: Vec<SafetensorsFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_findings: Vec<TemplateFinding>,
    pub integrity: &'static str,
    pub network_contact: bool,
    pub runtime_authorized: bool,
    pub transfer_authorized: bool,
    pub vault_mutated: bool,
}

#[derive(Debug, Serialize)]
pub struct SafetensorsFile {
    pub path: String,
    pub status: &'static str,
    pub reason: &'static str,
    pub header_bytes: Option<u64>,
    pub tensor_count: usize,
}

/// Audit `.safetensors` headers and template/tokenizer metadata files listed in
/// one published `modelprepper-bundle.json`. No catalog writes or network I/O.
pub fn inspect_safetensors(directory: &Path) -> Result<SafetensorsInspection> {
    let bundle = seal::read_published_bundle(&directory.join(seal::BUNDLE_NAME))?;
    let mut files = Vec::new();
    let mut template_findings = Vec::new();
    for file in &bundle.files {
        let lower = file.path.to_ascii_lowercase();
        if lower.ends_with(".safetensors") {
            let mut item = SafetensorsFile {
                path: file.path.clone(),
                status: "not_inspected",
                reason: "file_limit",
                header_bytes: None,
                tensor_count: 0,
            };
            if files.len() < FILE_LIMIT {
                match open_regular(&directory.join(&item.path), file.size_bytes) {
                    Err(reason) => item.reason = reason,
                    Ok(mut input) => match audit_file(&mut input, file.size_bytes) {
                        Ok((header_bytes, tensor_count)) => {
                            item.status = "inspected";
                            item.reason = "layout_checked";
                            item.header_bytes = Some(header_bytes);
                            item.tensor_count = tensor_count;
                        }
                        Err(reason) => {
                            item.status = "review_needed";
                            item.reason = reason;
                        }
                    },
                }
            }
            files.push(item);
        } else if (lower.ends_with(".jinja")
            || lower == "tokenizer_config.json"
            || lower.ends_with("/tokenizer_config.json"))
            && let Ok(text) = read_bounded_utf8(&directory.join(&file.path), TEMPLATE_LIMIT)
        {
            template_findings.extend(lint_template_text(&file.path, &text));
        }
    }
    let skipped = files.iter().filter(|f| f.status == "not_inspected").count();
    let (status, reason) = if files.is_empty() && template_findings.is_empty() {
        ("not_inspected", "no_safetensors")
    } else if !files.is_empty() && skipped == files.len() {
        ("not_inspected", "all_skipped")
    } else if files.iter().any(|f| f.status == "review_needed") {
        ("review_needed", "file_findings")
    } else if !template_findings.is_empty() {
        ("review_needed", "template_findings")
    } else if skipped != 0 {
        ("review_needed", "partial_coverage")
    } else {
        ("inspected", "layout_checked")
    };
    Ok(SafetensorsInspection {
        schema_version: 1,
        bundle_id: bundle.bundle_id,
        status,
        reason,
        selected: files.len(),
        skipped,
        files,
        template_findings,
        integrity: "not_checked",
        network_contact: false,
        runtime_authorized: false,
        transfer_authorized: false,
        vault_mutated: false,
    })
}

fn open_regular(path: &Path, expected: u64) -> std::result::Result<File, &'static str> {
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

pub(super) fn read_bounded_utf8(path: &Path, limit: u64) -> Result<String> {
    check_path(path)?;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| Error::new("file_unavailable", "metadata file unavailable"))?;
    if !meta.is_file() || is_link_or_reparse(&meta) || meta.len() > limit {
        return Err(Error::new("file_skipped", "metadata file skipped"));
    }
    let mut text = String::new();
    File::open(path)
        .map_err(|_| Error::new("file_unavailable", "metadata file unavailable"))?
        .take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::new("invalid_utf8", "metadata file is not UTF-8"))?;
    if text.len() as u64 > limit {
        return Err(Error::new("file_too_large", "metadata file exceeds cap"));
    }
    Ok(text)
}

/// Element size in bits for recognized Safetensors dtypes.
fn dtype_bits(dtype: &str) -> Option<u64> {
    Some(match dtype {
        "BOOL" | "U8" | "I8" | "F8_E5M2" | "F8_E4M3" | "F8_E8M0" => 8,
        "I16" | "U16" | "F16" | "BF16" => 16,
        "I32" | "U32" | "F32" => 32,
        "I64" | "U64" | "F64" => 64,
        "F4" => 4,
        "C64" => 64,
        _ => return None,
    })
}

fn audit_file(file: &mut File, total_len: u64) -> std::result::Result<(u64, usize), &'static str> {
    if total_len < 8 {
        return Err("truncated_header");
    }
    let mut prefix = [0u8; 8];
    file.read_exact(&mut prefix).map_err(|_| "read_failed")?;
    let header_len = u64::from_le_bytes(prefix);
    if header_len == 0 || header_len > HEADER_LIMIT {
        return Err("header_size_exceeded");
    }
    let data_start = 8_u64
        .checked_add(header_len)
        .ok_or("header_size_exceeded")?;
    if data_start > total_len {
        return Err("truncated_header");
    }
    let data_len = total_len - data_start;
    let mut header_bytes = vec![0u8; header_len as usize];
    file.read_exact(&mut header_bytes)
        .map_err(|_| "read_failed")?;
    let header_str = std::str::from_utf8(&header_bytes).map_err(|_| "invalid_header_utf8")?;
    let root: Value = serde_json::from_str(header_str).map_err(|_| "invalid_header_json")?;
    let Some(map) = root.as_object() else {
        return Err("invalid_header_json");
    };
    let mut ranges = Vec::new();
    for (name, entry) in map {
        if name == "__metadata__" {
            if !entry.is_object() {
                return Err("invalid_metadata");
            }
            continue;
        }
        let Some(obj) = entry.as_object() else {
            return Err("invalid_tensor");
        };
        let Some(dtype) = obj.get("dtype").and_then(Value::as_str) else {
            return Err("invalid_tensor");
        };
        let Some(bits) = dtype_bits(dtype) else {
            return Err("unsupported_dtype");
        };
        let Some(shape_vals) = obj.get("shape").and_then(Value::as_array) else {
            return Err("invalid_tensor");
        };
        let mut elements = 1_u64;
        for dim in shape_vals {
            let Some(d) = dim.as_u64() else {
                return Err("invalid_tensor");
            };
            elements = elements.checked_mul(d).ok_or("tensor_size_overflow")?;
        }
        let expected_bits = elements.checked_mul(bits).ok_or("tensor_size_overflow")?;
        if !expected_bits.is_multiple_of(8) {
            return Err("invalid_tensor_alignment");
        }
        let expected_bytes = expected_bits / 8;
        let Some(offsets) = obj.get("data_offsets").and_then(Value::as_array) else {
            return Err("invalid_tensor");
        };
        if offsets.len() != 2 {
            return Err("invalid_tensor");
        }
        let (Some(start), Some(end)) = (offsets[0].as_u64(), offsets[1].as_u64()) else {
            return Err("invalid_tensor");
        };
        if start > end || end > data_len {
            return Err("offset_out_of_bounds");
        }
        if end - start != expected_bytes {
            return Err("tensor_size_mismatch");
        }
        ranges.push((start, end));
    }
    ranges.sort_unstable();
    let mut cursor = 0_u64;
    for (start, end) in &ranges {
        if *start < cursor {
            return Err("overlapping_tensors");
        }
        if *start > cursor {
            return Err("unexplained_gap");
        }
        cursor = *end;
    }
    if cursor != data_len {
        return Err("trailing_unindexed_bytes");
    }
    Ok((header_len, ranges.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_safetensors(header_json: &str, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(header_json.len() as u64).to_le_bytes());
        bytes.extend_from_slice(header_json.as_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    fn run_audit(bytes: &[u8]) -> std::result::Result<(u64, usize), &'static str> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
        use std::io::Seek;
        file.rewind().unwrap();
        audit_file(&mut file, bytes.len() as u64)
    }

    #[test]
    fn valid_safetensors_passes_audit() {
        let header = r#"{"__metadata__":{"format":"pt"},"w":{"dtype":"F32","shape":[2,2],"data_offsets":[0,16]}}"#;
        let bytes = make_safetensors(header, &[0u8; 16]);
        let (hlen, count) = run_audit(&bytes).unwrap();
        assert_eq!(hlen, header.len() as u64);
        assert_eq!(count, 1);
    }

    #[test]
    fn catches_overlapping_trailing_and_bad_offsets() {
        let overlap = r#"{"a":{"dtype":"U8","shape":[4],"data_offsets":[0,4]},"b":{"dtype":"U8","shape":[4],"data_offsets":[2,6]}}"#;
        assert_eq!(
            run_audit(&make_safetensors(overlap, &[0u8; 6])),
            Err("overlapping_tensors")
        );
        let trailing = r#"{"a":{"dtype":"U8","shape":[4],"data_offsets":[0,4]}}"#;
        assert_eq!(
            run_audit(&make_safetensors(trailing, &[0u8; 8])),
            Err("trailing_unindexed_bytes")
        );
        let oob = r#"{"a":{"dtype":"U8","shape":[8],"data_offsets":[0,8]}}"#;
        assert_eq!(
            run_audit(&make_safetensors(oob, &[0u8; 4])),
            Err("offset_out_of_bounds")
        );
        assert_eq!(run_audit(&[0u8; 4]), Err("truncated_header"));
        let bad_utf8 = {
            let mut v = Vec::new();
            v.extend_from_slice(&2_u64.to_le_bytes());
            v.extend_from_slice(&[0xff, 0xfe]);
            v
        };
        assert_eq!(run_audit(&bad_utf8), Err("invalid_header_utf8"));
    }

    #[test]
    fn example_readiness_safetensors_passes_or_reports_cleanly() {
        let data = include_bytes!("../../../examples/readiness/model.safetensors");
        // The readiness example file is a small placeholder rather than a full safetensors binary.
        assert_eq!(run_audit(data), Err("truncated_header"));
    }

    #[test]
    fn inspect_safetensors_audits_bundle_and_lints_templates() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let st_header = r#"{"w":{"dtype":"F32","shape":[1],"data_offsets":[0,4]}}"#;
        let st_bytes = make_safetensors(st_header, &[0u8; 4]);
        let tpl = b"{{ ''.__subclasses__() }}\xe2\x80\xae";
        std::fs::write(root.join("model.safetensors"), &st_bytes).unwrap();
        std::fs::write(root.join("chat_template.jinja"), tpl).unwrap();
        let bundle = serde_json::json!({
            "schema_version": 1,
            "bundle_id": "a".repeat(64),
            "source": {
                "endpoint": "https://huggingface.co",
                "repo_type": "model",
                "repo_id": "example/model",
                "requested_revision": "main",
                "resolved_revision": "0123456789abcdef0123456789abcdef01234567",
                "gated": false,
                "private": false
            },
            "profile": "publisher-safetensors-v1",
            "rights": {"license_id": "mit", "status": "matched"},
            "files": [
                {
                    "path": "model.safetensors",
                    "size_bytes": st_bytes.len(),
                    "sha256": crate::plan::digest(&st_bytes)
                },
                {
                    "path": "chat_template.jinja",
                    "size_bytes": tpl.len(),
                    "sha256": crate::plan::digest(tpl)
                }
            ],
            "excluded": [],
            "dependencies": [],
            "provenance": "local-baseline"
        });
        std::fs::write(
            root.join(seal::BUNDLE_NAME),
            serde_json::to_vec(&bundle).unwrap(),
        )
        .unwrap();
        let report = inspect_safetensors(&root).unwrap();
        assert_eq!(report.status, "review_needed");
        assert_eq!(report.reason, "template_findings");
        assert_eq!(report.files[0].status, "inspected");
        assert_eq!(report.files[0].tensor_count, 1);
        assert!(
            report
                .template_findings
                .iter()
                .any(|f| f.code == "jinja_sandbox_pattern")
        );
        assert!(
            report
                .template_findings
                .iter()
                .any(|f| f.code == "bidi_control_character")
        );
        let rendered = crate::present::render_safetensors_inspection(&report, 80);
        assert!(
            rendered.contains("model.safetensors") && rendered.contains("jinja_sandbox_pattern")
        );

        // Cover clean bundle with no safetensors/templates and a bundle with bad header JSON/dtypes.
        let empty_bundle = serde_json::json!({
            "schema_version": 1,
            "bundle_id": "b".repeat(64),
            "source": bundle["source"],
            "profile": "publisher-safetensors-v1",
            "rights": {"license_id": "mit", "status": "matched"},
            "files": [{"path": "README.md", "size_bytes": 2, "sha256": crate::plan::digest(b"hi")}],
            "excluded": [],
            "dependencies": [],
            "provenance": "local-baseline"
        });
        std::fs::write(root.join("README.md"), b"hi").unwrap();
        std::fs::write(
            root.join(seal::BUNDLE_NAME),
            serde_json::to_vec(&empty_bundle).unwrap(),
        )
        .unwrap();
        assert_eq!(inspect_safetensors(&root).unwrap().reason, "no_safetensors");

        // Exercise remaining audit_file validation branches.
        let bad_cases: Vec<(&str, &[u8], &str)> = vec![
            (r#"{"__metadata__":"not-obj"}"#, &[], "invalid_metadata"),
            (r#"{"t":"not-obj"}"#, &[], "invalid_tensor"),
            (
                r#"{"t":{"shape":[1],"data_offsets":[0,1]}}"#,
                &[],
                "invalid_tensor",
            ),
            (
                r#"{"t":{"dtype":"BAD","shape":[1],"data_offsets":[0,1]}}"#,
                &[],
                "unsupported_dtype",
            ),
            (
                r#"{"t":{"dtype":"F16","data_offsets":[0,2]}}"#,
                &[],
                "invalid_tensor",
            ),
            (
                r#"{"t":{"dtype":"F16","shape":["x"],"data_offsets":[0,2]}}"#,
                &[],
                "invalid_tensor",
            ),
            (
                r#"{"t":{"dtype":"F4","shape":[1],"data_offsets":[0,1]}}"#,
                &[],
                "invalid_tensor_alignment",
            ),
            (
                r#"{"t":{"dtype":"I16","shape":[1]}}"#,
                &[],
                "invalid_tensor",
            ),
            (
                r#"{"t":{"dtype":"I32","shape":[1],"data_offsets":[0]}}"#,
                &[],
                "invalid_tensor",
            ),
            (
                r#"{"t":{"dtype":"I64","shape":[1],"data_offsets":["a",8]}}"#,
                &[],
                "invalid_tensor",
            ),
            (
                r#"{"t":{"dtype":"BOOL","shape":[2],"data_offsets":[0,4]}}"#,
                &[0u8; 4],
                "tensor_size_mismatch",
            ),
            (
                r#"{"t":{"dtype":"U8","shape":[2],"data_offsets":[2,4]}}"#,
                &[0u8; 4],
                "unexplained_gap",
            ),
            (r#"[]"#, &[], "invalid_header_json"),
            (r#"{bad"#, &[], "invalid_header_json"),
        ];
        for (hdr, payload, expected) in bad_cases {
            assert_eq!(
                run_audit(&make_safetensors(hdr, payload)),
                Err(expected),
                "header={hdr}"
            );
        }
        assert_eq!(
            run_audit(&make_safetensors("", &[])),
            Err("header_size_exceeded")
        );
        let mut huge = Vec::new();
        huge.extend_from_slice(&(HEADER_LIMIT + 1).to_le_bytes());
        assert_eq!(run_audit(&huge), Err("header_size_exceeded"));
        for dt in [
            "BOOL", "U8", "I8", "F8_E5M2", "F8_E4M3", "F8_E8M0", "I16", "U16", "F16", "BF16",
            "I32", "U32", "F32", "I64", "U64", "F64", "F4", "C64",
        ] {
            assert!(dtype_bits(dt).is_some());
        }
        // Clean bundle with only a valid safetensors file -> inspected.
        let clean_bundle = serde_json::json!({
            "schema_version": 1,
            "bundle_id": "c".repeat(64),
            "source": bundle["source"],
            "profile": "publisher-safetensors-v1",
            "rights": {"license_id": "mit", "status": "matched"},
            "files": [{"path": "model.safetensors", "size_bytes": st_bytes.len(), "sha256": crate::plan::digest(&st_bytes)}],
            "excluded": [],
            "dependencies": [],
            "provenance": "local-baseline"
        });
        std::fs::write(
            root.join(seal::BUNDLE_NAME),
            serde_json::to_vec(&clean_bundle).unwrap(),
        )
        .unwrap();
        let clean_report = inspect_safetensors(&root).unwrap();
        assert_eq!(clean_report.status, "inspected");
        // Size mismatch on open_regular -> not_inspected.
        std::fs::write(root.join("model.safetensors"), b"short").unwrap();
        let changed = inspect_safetensors(&root).unwrap();
        assert_eq!(changed.files[0].reason, "size_changed");
        // Missing file -> file_unavailable.
        std::fs::remove_file(root.join("model.safetensors")).unwrap();
        let missing = inspect_safetensors(&root).unwrap();
        assert_eq!(missing.files[0].reason, "file_unavailable");
        // Invalid UTF-8 template is skipped cleanly.
        assert!(read_bounded_utf8(&root.join("missing.jinja"), TEMPLATE_LIMIT).is_err());
        std::fs::write(root.join("bad.jinja"), [0xff, 0xfe]).unwrap();
        assert!(read_bounded_utf8(&root.join("bad.jinja"), TEMPLATE_LIMIT).is_err());
        std::fs::write(root.join("big.jinja"), vec![b'a'; 16]).unwrap();
        assert!(read_bounded_utf8(&root.join("big.jinja"), 8).is_err());
    }
}
