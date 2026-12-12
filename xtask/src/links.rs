//! Local Markdown link check. External URLs and anchors are not checked.

use std::fs;
use std::path::{Path, PathBuf};

use crate::Result;

const SKIPPED: [&str; 4] = [".git", "node_modules", "target", "coverage"];

pub fn main(root: &Path) -> Result<()> {
    let errors = check_links(root)?;
    if errors.is_empty() {
        println!("Local Markdown file links pass. External URLs and anchors are not checked.");
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

pub fn markdown_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(root)
        .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
        .map_err(crate::io(root.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if SKIPPED.iter().any(|skip| name == *skip) {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(crate::io(entry.path().display()))?;
        if kind.is_dir() {
            files.extend(markdown_files(&entry.path())?);
        } else if kind.is_file() && name.to_string_lossy().ends_with(".md") {
            files.push(entry.path());
        }
    }
    Ok(files)
}

pub fn check_links(root: &Path) -> Result<Vec<String>> {
    let mut errors = Vec::new();
    for file in markdown_files(root)? {
        let text = fs::read_to_string(&file).map_err(crate::io(file.display()))?;
        let shown = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .display()
            .to_string();
        for target in link_targets(&strip_fences(&text)) {
            let lower = target.to_ascii_lowercase();
            if has_scheme(&lower) || target.starts_with('#') || target.starts_with("//") {
                continue;
            }
            let raw = target.split(['?', '#']).next().unwrap_or_default();
            let Some(path) = percent_decode(raw) else {
                errors.push(format!("{shown}: invalid URL encoding: {target}"));
                continue;
            };
            let parent = file.parent().unwrap_or(root);
            if !parent.join(&path).exists() {
                errors.push(format!("{shown}: missing local target: {target}"));
            }
        }
    }
    Ok(errors)
}

/// Drop fenced blocks that open with ``` and close with a later ```.
fn strip_fences(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let Some(newline) = after.find('\n') else {
            break;
        };
        let Some(close) = after[newline + 1..].find("```") else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &after[newline + 1 + close + 3..];
    }
    out.push_str(rest);
    out
}

/// Targets of `[text](target)` and `![alt](target "title")` links.
fn link_targets(text: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut index = 0;
    while let Some(offset) = text[index..].find('[') {
        let open = index + offset;
        match link_at(&text[open..]) {
            Some((target, length)) => {
                let target = target.strip_prefix('<').unwrap_or(target);
                let target = target.strip_suffix('>').unwrap_or(target);
                targets.push(target.to_owned());
                index = open + length;
            }
            None => index = open + 1,
        }
    }
    targets
}

/// Match one link starting at `[`; return the raw target and the match length.
fn link_at(text: &str) -> Option<(&str, usize)> {
    let close = text.find(']')?;
    let rest = text[close + 1..].strip_prefix('(')?;
    let start = close + 2;
    let mut candidates = Vec::new();
    if rest.starts_with('<')
        && let Some(end) = rest[1..].find('>')
        && end > 0
    {
        candidates.push(end + 2);
    }
    let plain = rest
        .find(|c: char| c.is_whitespace() || c == ')')
        .unwrap_or(rest.len());
    if plain > 0 {
        candidates.push(plain);
    }
    for length in candidates {
        let target = &rest[..length];
        let after = &rest[length..];
        if after.starts_with(')') {
            return Some((target, start + length + 1));
        }
        let trimmed = after.trim_start();
        if trimmed.len() < after.len()
            && let Some(title) = trimmed.strip_prefix('"')
            && let Some(end) = title.find('"')
            && title[end + 1..].starts_with(')')
        {
            let used = after.len() - title.len() + end + 2;
            return Some((target, start + length + used));
        }
    }
    None
}

fn has_scheme(lower: &str) -> bool {
    let Some(colon) = lower.find(':') else {
        return false;
    };
    let scheme = &lower[..colon];
    scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            // Exactly two hex digits, as decodeURIComponent requires.
            let pair = text.get(index + 1..index + 3)?;
            if !pair.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(pair, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let path = root.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        root
    }

    #[test]
    fn checks_nested_paths_images_encoded_spaces_fragments_and_extensionless_files() {
        let root = fixture(&[
            (
                "README.md",
                "[doc](docs/guide.md#intro) [license](LICENSE) ![image](image.svg) [space](<docs/a b.md>) [encoded](docs/a%20b.md?x=1)",
            ),
            ("docs/guide.md", "[root](../README.md \"Home\")"),
            ("docs/a b.md", "# File"),
            ("LICENSE", "MIT"),
            ("image.svg", "<svg/>"),
        ]);
        assert_eq!(check_links(root.path()).unwrap(), Vec::<String>::new());
        assert_eq!(markdown_files(root.path()).unwrap().len(), 3);
    }

    #[test]
    fn reports_broken_paths_and_invalid_encoding() {
        let root = fixture(&[("README.md", "[broken](missing.md) [bad](bad%ZZ.md)")]);
        let errors = check_links(root.path()).unwrap();
        assert_eq!(errors.len(), 2);
        assert!(
            errors[0].contains("missing local target: missing.md"),
            "{errors:?}"
        );
        assert!(errors[1].contains("invalid URL encoding"), "{errors:?}");
        let root = fixture(&[(
            "README.md",
            "[bad](%FF.md) [title](gone.md \"t\") [sign](%+1.md)",
        )]);
        let errors = check_links(root.path()).unwrap();
        assert!(errors[0].contains("invalid URL encoding"), "{errors:?}");
        assert!(
            errors[1].contains("missing local target: gone.md"),
            "{errors:?}"
        );
        assert!(
            errors[2].contains("invalid URL encoding: %+1.md"),
            "{errors:?}"
        );
    }

    #[test]
    fn ignores_external_links_fragment_links_code_fences_and_generated_directories() {
        let root = fixture(&[
            (
                "README.md",
                "[web](https://example.com) [mail](mailto:a@example.com) [anchor](#intro) [web](//example.com)\n```text\n[example](absent.md)\n```",
            ),
            ("node_modules/broken.md", "[bad](absent.md)"),
            (".git/broken.md", "[bad](absent.md)"),
            ("target/broken.md", "[bad](absent.md)"),
            ("coverage/broken.md", "[bad](absent.md)"),
            ("notes.txt", "[bad](absent.md)"),
        ]);
        assert_eq!(check_links(root.path()).unwrap(), Vec::<String>::new());
        assert_eq!(markdown_files(root.path()).unwrap().len(), 1);
    }

    #[test]
    fn parses_link_shapes_like_the_markdown_pattern() {
        assert_eq!(
            link_targets("[a](x.md) [b] (y.md) [c](z.md \"T\") [d](<p q.md>) [e](<r.md) [f]()"),
            vec!["x.md", "z.md", "p q.md", "r.md"]
        );
        assert_eq!(strip_fences("a```x\n[l](m)\n```b```c"), "ab```c");
    }
}
