//! Read-only comparison of a local folder with a resolved inventory.
use crate::{
    Error, Inventory, Result,
    integrity::hash_exact,
    inventory::{HashAlgorithm, SourceFile},
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::Path,
};

#[derive(Debug, Serialize)]
pub struct Verification {
    pub schema_version: u32,
    pub mode: &'static str,
    pub ok: bool,
    pub repo_id: String,
    pub resolved_revision: String,
    pub files: Vec<VerifiedFile>,
    /// Inventory paths whose bytes matched. This is the only set adoption copies.
    pub selected: Vec<String>,
    /// Unselected paths and absent optional files. They are not copied or sealed.
    pub excluded: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_findings: Vec<crate::vault::TemplateFinding>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct VerifiedFile {
    pub path: String,
    pub status: &'static str,
}

/// Verifies only the files `admit` accepts, so adoption copies exactly the set a
/// fetch of the same plan would seal. A rejected file is never opened; it is
/// reported as excluded, even when the inventory marks it required.
pub fn verify_selection(
    inventory: &Inventory,
    root: &Path,
    admit: &dyn Fn(&SourceFile) -> bool,
    progress: &mut dyn FnMut(&str, u64, u64),
) -> Result<Verification> {
    inventory.validate()?;
    let root_meta = fs::symlink_metadata(root)
        .map_err(|error| Error::new("path_not_found", format!("{}: {error}", root.display())))?;
    if link_or_reparse(&root_meta) || !root_meta.is_dir() {
        return Err(Error::new(
            "unsafe_path",
            "local model path must be a real directory",
        ));
    }
    let mut files = Vec::new();
    let mut problems = Vec::new();
    let mut selected = Vec::new();
    let mut excluded = Vec::new();
    let mut template_findings = Vec::new();
    let mut known = BTreeSet::new();
    for file in &inventory.files {
        known.insert(known_key(&file.path));
        if file.role == crate::inventory::Role::RepositoryCode {
            // Untrusted repository code is never opened, hashed, copied, or sealed.
            excluded.push(file.path.clone());
            files.push(VerifiedFile {
                path: file.path.clone(),
                status: "untrusted_code_excluded",
            });
            continue;
        }
        if !admit(file) {
            // Outside the selected set: not opened, hashed, copied, or sealed.
            excluded.push(file.path.clone());
            files.push(VerifiedFile {
                path: file.path.clone(),
                status: "not_selected",
            });
            continue;
        }
        let status = file_status(root, file, progress)?;
        if status == "match" {
            let lower = file.path.to_ascii_lowercase();
            const MAX_TEMPLATE_BYTES: u64 = 2 * 1024 * 1024;
            if (lower.ends_with(".jinja")
                || lower == "tokenizer_config.json"
                || lower.ends_with("/tokenizer_config.json"))
                && file.size_bytes <= MAX_TEMPLATE_BYTES
                && matches!(metadata_nofollow(root, &file.path), Ok(Some(m)) if m.is_file())
                && let Ok(fh) = File::open(local_path(root, &file.path))
            {
                let mut text = String::new();
                use std::io::Read;
                if fh
                    .take(MAX_TEMPLATE_BYTES + 1)
                    .read_to_string(&mut text)
                    .is_ok()
                    && text.len() as u64 <= MAX_TEMPLATE_BYTES
                {
                    template_findings.extend(crate::vault::lint_template_text(&file.path, &text));
                }
            }
            selected.push(file.path.clone());
        } else if status == "missing" && !file.required {
            excluded.push(file.path.clone());
        } else if status != "match" {
            problems.push(format!("{} {status}", file.path));
        }
        files.push(VerifiedFile {
            path: file.path.clone(),
            status,
        });
    }
    let mut extras = Vec::new();
    walk(root, root, &mut extras)?;
    extras.sort();
    for path in extras {
        if known.contains(&known_key(&path)) {
            continue;
        }
        files.push(VerifiedFile {
            path,
            status: "extra",
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    selected.sort();
    excluded.sort();
    Ok(Verification {
        schema_version: 1,
        mode: "local_verification",
        ok: problems.is_empty(),
        repo_id: inventory.source.repo_id.clone(),
        resolved_revision: inventory.source.resolved_revision.clone(),
        message: problems.join("; "),
        files,
        selected,
        excluded,
        template_findings,
    })
}

/// A matching subset is only a model if it includes a weight. Check after
/// reporting mismatches so a damaged weight still gets a file-level diagnosis.
pub(crate) fn require_weight(inventory: &Inventory, report: &Verification) -> Result<()> {
    if inventory.files.iter().any(|file| {
        file.role == crate::inventory::Role::Weight
            && report.selected.binary_search(&file.path).is_ok()
    }) {
        return Ok(());
    }
    Err(Error::new(
        "no_selected_weights",
        "No model weights matched this selection. Check the file profile and selected paths.",
    ))
}

/// The frozen file set for copy, manifest, retry, and move cleanup.
pub fn selected_sources(inventory: &Inventory, report: &Verification) -> Result<Vec<SourceFile>> {
    let mut chosen = Vec::new();
    for path in &report.selected {
        let Some(file) = inventory.files.iter().find(|file| file.path == *path) else {
            return Err(Error::new(
                "verification_inconsistent",
                format!("{path} is not in the resolved inventory"),
            ));
        };
        let matched = report
            .files
            .iter()
            .any(|item| item.path == *path && item.status == "match");
        if !matched {
            return Err(Error::new(
                "verification_inconsistent",
                format!("{path} is not a verified match"),
            ));
        }
        chosen.push(file.clone());
    }
    for file in &report.files {
        if file.status == "match" && !report.selected.iter().any(|path| path == &file.path) {
            return Err(Error::new(
                "verification_inconsistent",
                format!("{} matched but was left out of the frozen set", file.path),
            ));
        }
    }
    chosen.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(chosen)
}

pub(crate) fn file_status(
    root: &Path,
    file: &SourceFile,
    progress: &mut dyn FnMut(&str, u64, u64),
) -> Result<&'static str> {
    let Some(meta) = metadata_nofollow(root, &file.path)? else {
        return Ok("missing");
    };
    if !meta.is_file() {
        return Ok("hash_mismatch");
    }
    if meta.len() != file.size_bytes {
        return Ok("size_mismatch");
    }
    let Some(expected) = &file.upstream_hash else {
        return Ok("hash_mismatch");
    };
    let path = local_path(root, &file.path);
    let handle = File::open(&path)
        .map_err(|error| Error::new("input_read_failed", format!("{}: {error}", file.path)))?;
    let streamed = match hash_exact(handle, file.size_bytes, expected.algorithm, |done| {
        progress(&file.path, done, file.size_bytes);
    }) {
        Ok(streamed) => streamed,
        Err(error) if error.code == "size_mismatch" => return Ok("size_mismatch"),
        Err(error) => return Err(error),
    };
    let actual = match expected.algorithm {
        HashAlgorithm::Sha256 => streamed.sha256,
        HashAlgorithm::GitSha1 => streamed
            .git_sha1
            .expect("git_sha1 computed for git_sha1 identity"),
    };
    Ok(if actual == expected.value {
        "match"
    } else {
        "hash_mismatch"
    })
}

fn link_or_reparse(meta: &fs::Metadata) -> bool {
    let linked = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        linked || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    linked
}

pub(crate) fn local_path(root: &Path, rel: &str) -> std::path::PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

pub(crate) fn metadata_nofollow(root: &Path, rel: &str) -> Result<Option<fs::Metadata>> {
    let mut current = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(Error::new("input_read_failed", format!("{rel}: {error}")));
            }
        };
        if link_or_reparse(&meta) {
            return Err(Error::new(
                "unsafe_path",
                format!("{rel} is a symlink or reparse point and was not followed"),
            ));
        }
        let last = index + 1 == parts.len();
        if last {
            return Ok(Some(meta));
        }
        if !meta.is_dir() {
            return Err(Error::new(
                "unsafe_path",
                format!("{rel} has a non-directory ancestor"),
            ));
        }
    }
    Ok(None)
}

fn walk(root: &Path, start: &Path, files: &mut Vec<String>) -> Result<()> {
    const MAX_WALK_DEPTH: usize = 64;
    const MAX_WALK_ENTRIES: usize = 200_000;
    let mut stack = vec![(start.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_WALK_DEPTH {
            return Err(Error::new(
                "unsafe_path",
                "local model directory exceeds maximum nesting depth",
            ));
        }
        for entry in fs::read_dir(&dir).map_err(|error| {
            Error::new("input_read_failed", format!("{}: {error}", dir.display()))
        })? {
            seen += 1;
            if seen > MAX_WALK_ENTRIES {
                return Err(Error::new(
                    "unsafe_path",
                    "local model directory exceeds maximum entry count",
                ));
            }
            let entry =
                entry.map_err(|error| Error::new("input_read_failed", error.to_string()))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|error| Error::new("input_read_failed", error.to_string()))?;
            let rel = path.strip_prefix(root).map_err(|_| {
                Error::new("unsafe_path", "walked outside the local model directory")
            })?;
            let rel = rel
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            // A directory junction is a directory and a reparse point. Record the
            // link itself and do not list the tree it points at.
            if link_or_reparse(&meta) || meta.is_file() {
                files.push(rel);
            } else if meta.is_dir() {
                stack.push((path, depth + 1));
            } else {
                files.push(rel);
            }
        }
    }
    Ok(())
}

fn known_key(path: &str) -> String {
    #[cfg(any(windows, target_os = "macos"))]
    {
        path.to_ascii_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{EvidenceStatus, LicenseEvidence, Source, UpstreamHash};
    use std::io::Read;
    use tempfile::TempDir;

    /// Hash checks below are independent of profile admission, which has its own test.
    fn verify_tree(
        inventory: &Inventory,
        root: &Path,
        progress: &mut dyn FnMut(&str, u64, u64),
    ) -> Result<Verification> {
        verify_selection(inventory, root, &|_| true, progress)
    }

    fn inventory(files: Vec<SourceFile>) -> Inventory {
        Inventory {
            schema_version: 1,
            source: Source {
                endpoint: "https://huggingface.co".into(),
                repo_type: "model".into(),
                repo_id: "owner/model".into(),
                requested_revision: "main".into(),
                resolved_revision: "0123456789abcdef0123456789abcdef01234567".into(),
                gated: false,
                private: false,
            },
            complete: true,
            layout: "transformers-safetensors-v1".into(),
            license: LicenseEvidence {
                license_id: "mit".into(),
                status: EvidenceStatus::Matched,
                paths: vec!["LICENSE".into()],
            },
            files,
            base: None,
            tokenizer_directory: None,
        }
    }

    fn file(path: &str, bytes: &[u8], algorithm: HashAlgorithm, required: bool) -> SourceFile {
        let streamed = hash_exact(bytes, bytes.len() as u64, algorithm, |_| {}).unwrap();
        let value = match algorithm {
            HashAlgorithm::Sha256 => streamed.sha256,
            HashAlgorithm::GitSha1 => streamed.git_sha1.unwrap(),
        };
        SourceFile {
            path: path.into(),
            size_bytes: bytes.len() as u64,
            upstream_hash: Some(UpstreamHash { algorithm, value }),
            role: if path.ends_with(".safetensors") {
                crate::inventory::Role::Weight
            } else if path == "LICENSE" {
                crate::inventory::Role::License
            } else {
                crate::inventory::Role::Config
            },
            required,
        }
    }

    #[test]
    fn matches_required_files_and_names_damage_or_absence() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("model.safetensors"), b"weights").unwrap();
        fs::write(dir.path().join("LICENSE"), b"license").unwrap();
        fs::write(dir.path().join("notes.txt"), b"extra").unwrap();
        let before = fs::read(dir.path().join("model.safetensors")).unwrap();
        let good = inventory(vec![
            file("model.safetensors", b"weights", HashAlgorithm::Sha256, true),
            file("LICENSE", b"license", HashAlgorithm::GitSha1, true),
            file("README.md", b"optional", HashAlgorithm::GitSha1, false),
        ]);
        let mut updates = 0_u32;
        let report = verify_tree(&good, dir.path(), &mut |_, _, _| updates += 1).unwrap();
        assert!(report.ok, "{report:?}");
        assert!(report.message.is_empty());
        assert!(updates >= 2);
        assert!(
            report
                .files
                .iter()
                .any(|file| file.path == "notes.txt" && file.status == "extra")
        );
        assert!(
            report
                .files
                .iter()
                .any(|file| file.path == "README.md" && file.status == "missing")
        );
        assert!(!report.selected.iter().any(|path| path == "README.md"));
        assert!(report.excluded.iter().any(|path| path == "README.md"));
        let frozen = selected_sources(&good, &report).unwrap();
        assert!(!frozen.iter().any(|file| file.path == "README.md"));
        assert!(frozen.iter().all(|file| file.required));
        assert_eq!(
            fs::read(dir.path().join("model.safetensors")).unwrap(),
            before
        );

        let mut flipped = b"weights".to_vec();
        flipped[0] = b'W';
        fs::write(dir.path().join("model.safetensors"), &flipped).unwrap();
        let damaged = verify_tree(&good, dir.path(), &mut |_, _, _| {}).unwrap();
        assert!(!damaged.ok);
        assert!(damaged.message.contains("model.safetensors"));
        assert!(damaged.message.contains("hash_mismatch"));

        fs::remove_file(dir.path().join("model.safetensors")).unwrap();
        let missing = verify_tree(&good, dir.path(), &mut |_, _, _| {}).unwrap();
        assert!(!missing.ok);
        assert!(missing.message.contains("model.safetensors missing"));
    }

    #[test]
    fn optional_absence_is_excluded_and_optional_damage_still_fails() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("LICENSE"), b"license").unwrap();
        fs::write(dir.path().join("README.md"), b"optional").unwrap();
        let files = inventory(vec![
            file("LICENSE", b"license", HashAlgorithm::GitSha1, true),
            file(
                "model.safetensors",
                b"weights",
                HashAlgorithm::Sha256,
                false,
            ),
            file("README.md", b"optional", HashAlgorithm::GitSha1, false),
        ]);
        let absent = verify_tree(&files, dir.path(), &mut |_, _, _| {}).unwrap();
        assert!(absent.ok, "{absent:?}");
        assert_eq!(absent.excluded, vec!["model.safetensors".to_owned()]);
        assert!(absent.selected.iter().any(|path| path == "README.md"));
        assert!(absent.selected.iter().any(|path| path == "LICENSE"));
        let frozen = selected_sources(&files, &absent).unwrap();
        assert_eq!(frozen.len(), 2);

        fs::write(dir.path().join("README.md"), b"damaged").unwrap();
        let damaged = verify_tree(&files, dir.path(), &mut |_, _, _| {}).unwrap();
        assert!(!damaged.ok);
        assert!(damaged.message.contains("README.md"));
        assert!(!damaged.excluded.iter().any(|path| path == "README.md"));
        assert!(
            damaged
                .excluded
                .iter()
                .any(|path| path == "model.safetensors")
        );

        fs::remove_file(dir.path().join("LICENSE")).unwrap();
        fs::write(dir.path().join("README.md"), b"optional").unwrap();
        let required = verify_tree(&files, dir.path(), &mut |_, _, _| {}).unwrap();
        assert!(!required.ok);
        assert!(required.message.contains("LICENSE missing"));
        assert!(!required.excluded.iter().any(|path| path == "LICENSE"));
    }

    #[test]
    fn hashing_streams_in_bounded_chunks_and_reports_progress() {
        let data = vec![7_u8; 70_000];
        let mut reads = Vec::new();
        let mut reader = ChunkWatch {
            inner: data.as_slice(),
            reads: &mut reads,
        };
        let mut seen = Vec::new();
        let hashed = hash_exact(
            &mut reader,
            data.len() as u64,
            HashAlgorithm::Sha256,
            |done| seen.push(done),
        )
        .unwrap();
        assert!(reads.iter().all(|size| *size <= 64 * 1024));
        assert!(reads.len() >= 2);
        assert!(seen.len() >= 2);
        assert_eq!(*seen.last().unwrap(), data.len() as u64);
        assert_eq!(hashed.sha256.len(), 64);
    }

    fn point_directory(link: &std::path::Path, target: &std::path::Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .status()
                .unwrap();
            assert!(status.success(), "junction creation failed");
        }
    }

    #[test]
    fn directory_links_are_not_walked_or_accepted_as_the_root() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("model");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        fs::write(root.join("model.safetensors"), b"weights").unwrap();
        fs::write(root.join("LICENSE"), b"license").unwrap();
        point_directory(&root.join("escape"), &outside);
        let good = inventory(vec![
            file("model.safetensors", b"weights", HashAlgorithm::Sha256, true),
            file("LICENSE", b"license", HashAlgorithm::GitSha1, true),
        ]);
        let report = verify_tree(&good, &root, &mut |_, _, _| {}).unwrap();
        assert!(report.ok, "{report:?}");
        assert!(
            report
                .files
                .iter()
                .all(|item| !item.path.contains("secret"))
        );
        assert!(
            report
                .files
                .iter()
                .any(|item| item.path == "escape" && item.status == "extra")
        );
        let linked_root = tmp.path().join("linked-root");
        point_directory(&linked_root, &root);
        assert_eq!(
            verify_tree(&good, &linked_root, &mut |_, _, _| {})
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
    }

    #[test]
    fn verify_selection_lints_matched_jinja_templates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let bad_tpl = b"{{ ''.__class__.__mro__ }}";
        fs::write(root.join("chat_template.jinja"), bad_tpl).unwrap();
        fs::write(root.join("model.safetensors"), b"weights").unwrap();
        fs::write(root.join("LICENSE"), b"license").unwrap();
        let inv = inventory(vec![
            file("model.safetensors", b"weights", HashAlgorithm::Sha256, true),
            file("LICENSE", b"license", HashAlgorithm::GitSha1, true),
            file("chat_template.jinja", bad_tpl, HashAlgorithm::GitSha1, true),
        ]);
        let report = verify_tree(&inv, &root, &mut |_, _, _| {}).unwrap();
        assert!(report.ok);
        assert!(!report.template_findings.is_empty());
        assert_eq!(report.template_findings[0].path, "chat_template.jinja");

        let deep_root = tmp.path().join("deep");
        let mut cur = deep_root.clone();
        for i in 0..=66 {
            cur = cur.join(format!("d{i}"));
        }
        fs::create_dir_all(&cur).unwrap();
        let mut out = Vec::new();
        assert_eq!(
            walk(&deep_root, &deep_root, &mut out).unwrap_err().code,
            "unsafe_path"
        );
    }

    struct ChunkWatch<'a> {
        inner: &'a [u8],
        reads: &'a mut Vec<usize>,
    }

    impl Read for ChunkWatch<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads.push(buf.len());
            self.inner.read(buf)
        }
    }
}
