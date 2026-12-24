//! Verify that every emitted Error code in `src/` is documented in `docs/error-codes.md`.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::Result;

pub fn main(root: &Path, print: bool) -> Result<()> {
    let codes = collect_error_codes(&root.join("src"))?;
    if print {
        for code in &codes {
            println!("{code}");
        }
        return Ok(());
    }
    let catalog_path = root.join("docs/error-codes.md");
    let catalog = fs::read_to_string(&catalog_path).map_err(crate::io(catalog_path.display()))?;
    let mut missing = Vec::new();
    for code in &codes {
        let token = format!("`{code}`");
        if !catalog.contains(&token) {
            missing.push(code.clone());
        }
    }
    if missing.is_empty() {
        println!(
            "All {} emitted error codes are documented in docs/error-codes.md.",
            codes.len()
        );
        Ok(())
    } else {
        Err(format!(
            "docs/error-codes.md is missing {} error code(s):\n{}",
            missing.len(),
            missing.join("\n")
        ))
    }
}

fn rust_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(dir)
        .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
        .map_err(crate::io(dir.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().map_err(crate::io(path.display()))?;
        if kind.is_dir() {
            if entry.file_name() == "tests" {
                continue;
            }
            files.extend(rust_files(&path)?);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    Ok(files)
}

pub fn collect_error_codes(src_dir: &Path) -> Result<BTreeSet<String>> {
    let mut codes = BTreeSet::new();
    for path in rust_files(src_dir)? {
        let text = fs::read_to_string(&path).map_err(crate::io(path.display()))?;
        // Stop scanning at the first `#[cfg(test)]` module block in a file so
        // synthetic test-only codes do not pollute the production catalog.
        let prod = text
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or(&text);
        for needle in ["Error::new(", "Error::with_retry_after("] {
            let mut rest = prod;
            while let Some(pos) = rest.find(needle) {
                let after = rest[pos + needle.len()..].trim_start();
                if let Some(code) = after.strip_prefix('"').and_then(|s| {
                    let end = s.find('"')?;
                    Some(&s[..end])
                }) && is_valid_code(code)
                {
                    codes.insert(code.to_owned());
                }
                rest = &rest[pos + needle.len()..];
            }
        }
    }
    Ok(codes)
}

fn is_valid_code(code: &str) -> bool {
    !code.is_empty()
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
