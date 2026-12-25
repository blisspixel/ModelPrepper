//! Pinned GitHub Releases adapter for checksummed local runtime artifacts
//! (such as `llama.cpp`). Inspects metadata only; never downloads, extracts,
//! ranks, executes, or authorizes transfers.
use crate::{Error, Result, validation::validate_hex};
use serde::Serialize;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use url::Url;

const RELEASE_JSON_CAP: u64 = 2 * 1024 * 1024;
const API_BASE: &str = "https://api.github.com/repos";

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RuntimeReleasePreview {
    pub schema_version: u32,
    pub status: &'static str,
    pub repo: String,
    pub tag: String,
    pub api_url: String,
    pub ranked: bool,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RuntimeAsset {
    pub name: String,
    pub size_bytes: u64,
    pub download_url: String,
    pub sha256: Option<String>,
    pub matches_host_platform: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RuntimeReleaseReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub repo: String,
    pub tag_name: String,
    pub html_url: String,
    pub prerelease: bool,
    pub published_at: Option<String>,
    pub assets: Vec<RuntimeAsset>,
    pub matching_assets: usize,
    pub next_steps: Vec<&'static str>,
    pub ranked: bool,
    pub executed: bool,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

fn validate_repo_and_tag(repo: &str, tag: &str) -> Result<(String, String)> {
    let repo = repo.trim();
    let tag = tag.trim();
    let Some((owner, name)) = repo.split_once('/') else {
        return Err(Error::new(
            "invalid_runtime_repo",
            "expected GitHub repository as owner/name",
        ));
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && s != "."
            && s != ".."
    };
    if !valid_part(owner) || !valid_part(name) {
        return Err(Error::new(
            "invalid_runtime_repo",
            "GitHub repository must be a simple owner/name identifier",
        ));
    }
    if tag.is_empty()
        || tag.len() > 128
        || tag == "."
        || tag.contains("..")
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'~'))
    {
        return Err(Error::new(
            "invalid_runtime_tag",
            "release tag must be a bounded identifier using alphanumeric, '-', '_', '.', '+', or '~' characters",
        ));
    }
    Ok((format!("{owner}/{name}"), tag.to_owned()))
}

/// Offline preview of the exact GitHub Releases API endpoint for one pinned tag.
pub fn preview(repo: &str, tag: &str) -> Result<RuntimeReleasePreview> {
    let (repo, tag) = validate_repo_and_tag(repo, tag)?;
    Ok(RuntimeReleasePreview {
        schema_version: 1,
        status: "preview",
        api_url: format!("{API_BASE}/{repo}/releases/tags/{tag}"),
        repo,
        tag,
        ranked: false,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Parse a saved GitHub Releases JSON snapshot strictly offline (2 MiB cap).
pub fn inspect_snapshot(
    path: &Path,
    expected_repo: Option<&str>,
    expected_tag: Option<&str>,
) -> Result<RuntimeReleaseReport> {
    crate::vault::check_path(path)?;
    let meta = fs::symlink_metadata(path)
        .map_err(|_| Error::new("invalid_release_snapshot", "snapshot file does not exist"))?;
    if !meta.is_file() || meta.len() > RELEASE_JSON_CAP {
        return Err(Error::new(
            "invalid_release_snapshot",
            "release snapshot must be a regular file within 2 MiB",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| Error::new("invalid_release_snapshot", e.to_string()))?
        .take(RELEASE_JSON_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::new("invalid_release_snapshot", e.to_string()))?;
    if bytes.len() as u64 > RELEASE_JSON_CAP {
        return Err(Error::new(
            "invalid_release_snapshot",
            "release snapshot exceeds 2 MiB limit",
        ));
    }
    parse_release_json(&bytes, expected_repo, expected_tag, false)
}

/// Fetch and inspect metadata for one exact pinned GitHub Releases tag over
/// the configured proxy route. Never downloads or executes any release asset.
pub fn inspect_live(proxy: Option<&str>, repo: &str, tag: &str) -> Result<RuntimeReleaseReport> {
    let preview = preview(repo, tag)?;
    let url = Url::parse(&preview.api_url)
        .map_err(|_| Error::new("invalid_runtime_tag", "could not construct release URL"))?;
    let http = crate::update::ReleaseHttp::routed(proxy)?;
    let (status, bytes) =
        http.get_bytes(&url, Some("application/vnd.github+json"), RELEASE_JSON_CAP)?;
    if status != 200 {
        return Err(Error::new(
            "release_unavailable",
            format!("GitHub Releases API returned HTTP {status} for {repo} tag {tag}"),
        ));
    }
    parse_release_json(&bytes, Some(&preview.repo), Some(&preview.tag), true)
}

fn validate_github_https_url(raw: &str, field: &str) -> Result<()> {
    let parsed = Url::parse(raw).map_err(|_| {
        Error::new(
            "invalid_release_snapshot",
            format!("release {field} is not a valid URL"),
        )
    })?;
    let host = parsed.host_str().unwrap_or("");
    let trusted_host = matches!(
        host,
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    );
    if parsed.scheme() != "https"
        || !trusted_host
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.fragment().is_some()
    {
        return Err(Error::new(
            "invalid_release_snapshot",
            format!(
                "release {field} must use HTTPS on a trusted GitHub host without credentials or fragments"
            ),
        ));
    }
    Ok(())
}

fn asset_matches_host(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let os_ok = match std::env::consts::OS {
        "linux" => lower.contains("linux") || lower.contains("ubuntu"),
        "macos" => lower.contains("macos") || lower.contains("darwin"),
        "windows" => lower.contains("win") || lower.contains("windows"),
        _ => false,
    };
    let arch_ok = match std::env::consts::ARCH {
        "x86_64" => lower.contains("x64") || lower.contains("x86_64") || lower.contains("amd64"),
        "aarch64" => lower.contains("arm64") || lower.contains("aarch64"),
        _ => false,
    };
    os_ok && arch_ok
}

fn parse_release_json(
    bytes: &[u8],
    expected_repo: Option<&str>,
    expected_tag: Option<&str>,
    network_contact: bool,
) -> Result<RuntimeReleaseReport> {
    let val: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|_| Error::new("invalid_release_snapshot", "release JSON is invalid"))?;
    let Some(obj) = val.as_object() else {
        return Err(Error::new(
            "invalid_release_snapshot",
            "release JSON root must be an object",
        ));
    };
    let tag_name = obj
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::new("invalid_release_snapshot", "missing tag_name"))?
        .to_owned();
    let html_url = obj
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    if !html_url.is_empty() {
        validate_github_https_url(&html_url, "html_url")?;
    }
    let repo = expected_repo
        .map(str::to_owned)
        .or_else(|| infer_repo_from_url(&html_url))
        .unwrap_or_else(|| "unknown/unknown".into());
    if let Some(exp_tag) = expected_tag
        && tag_name != exp_tag
    {
        return Err(Error::new(
            "release_tag_mismatch",
            format!("release tag {tag_name} does not match expected {exp_tag}"),
        ));
    }
    if let Some(exp_repo) = expected_repo {
        let inferred = infer_repo_from_url(&html_url).ok_or_else(|| {
            Error::new(
                "release_repo_mismatch",
                "release html_url is missing or does not identify the expected GitHub repository",
            )
        })?;
        if !inferred.eq_ignore_ascii_case(exp_repo) {
            return Err(Error::new(
                "release_repo_mismatch",
                format!("release URL repository {inferred} does not match expected {exp_repo}"),
            ));
        }
    }
    let prerelease = obj
        .get("prerelease")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let published_at = obj
        .get("published_at")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let mut assets = Vec::new();
    if let Some(list) = obj.get("assets").and_then(serde_json::Value::as_array) {
        for item in list.iter().take(128) {
            let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if name.is_empty()
                || name.contains('/')
                || name.contains('\\')
                || name.contains("..")
                || name.chars().any(char::is_control)
            {
                return Err(Error::new(
                    "invalid_release_snapshot",
                    "release asset name contains unsafe characters or path separators",
                ));
            }
            let size_bytes = item
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let download_url = item
                .get("browser_download_url")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            if !download_url.is_empty() {
                validate_github_https_url(&download_url, "browser_download_url")?;
            }
            let sha256 = item
                .get("digest")
                .and_then(serde_json::Value::as_str)
                .and_then(|d| d.strip_prefix("sha256:"))
                .and_then(|hex| {
                    validate_hex(hex, 64)
                        .ok()
                        .map(|()| hex.to_ascii_lowercase())
                });
            let matches_host_platform = asset_matches_host(name);
            assets.push(RuntimeAsset {
                name: name.to_owned(),
                size_bytes,
                download_url,
                sha256,
                matches_host_platform,
            });
        }
    }
    let matching_assets = assets.iter().filter(|a| a.matches_host_platform).count();
    Ok(RuntimeReleaseReport {
        schema_version: 1,
        status: "inspected",
        repo,
        tag_name,
        html_url,
        prerelease,
        published_at,
        assets,
        matching_assets,
        next_steps: vec![
            "Download and verify the chosen runtime archive checksum and provenance independently.",
            "Preserve the extracted folder with `modelprepper keep-tools`.",
            "Associate it with a model plan via `modelprepper link-tools` and record its digest in a readiness recipe.",
        ],
        ranked: false,
        executed: false,
        network_contact,
        transfer_authorized: false,
    })
}

fn infer_repo_from_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    if parsed.host_str() != Some("github.com") {
        return None;
    }
    let mut segs = parsed.path_segments()?;
    let owner = segs.next()?;
    let name = segs.next()?;
    if owner.is_empty() || name.is_empty() {
        None
    } else {
        Some(format!("{owner}/{name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_and_snapshot_inspection_cover_matching_and_error_guards() {
        let p = preview("ggml-org/llama.cpp", "b5000").unwrap();
        assert_eq!(
            p.api_url,
            "https://api.github.com/repos/ggml-org/llama.cpp/releases/tags/b5000"
        );
        assert!(!p.network_contact);
        assert!(!p.transfer_authorized);
        assert!(!p.ranked);
        assert!(crate::present::render_runtime_release_preview(&p, 80).contains("b5000"));

        for (repo, tag) in [
            ("badrepo", "v1"),
            ("../x/y", "v1"),
            ("a/b", "v1/evil"),
            ("a/b", "v1..2"),
            ("a/b", "has space"),
            ("a/b", ""),
        ] {
            assert!(preview(repo, tag).is_err(), "{repo} / {tag}");
        }

        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let snap = root.join("release.json");
        let digest_hex = "a".repeat(64);
        let os_token = match std::env::consts::OS {
            "linux" => "linux",
            "macos" => "macos",
            _ => "windows",
        };
        let arch_token = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            _ => "x64",
        };
        let json = serde_json::json!({
            "tag_name": "b5000",
            "html_url": "https://github.com/ggml-org/llama.cpp/releases/tag/b5000",
            "prerelease": false,
            "published_at": "2026-12-01T00:00:00Z",
            "assets": [
                {
                    "name": format!("llama-b5000-bin-{os_token}-{arch_token}.zip"),
                    "size": 12345,
                    "browser_download_url": "https://github.com/ggml-org/llama.cpp/releases/download/b5000/a.zip",
                    "digest": format!("sha256:{digest_hex}")
                },
                {
                    "name": "unrelated-asset.tar.gz",
                    "size": 99,
                    "browser_download_url": "https://release-assets.githubusercontent.com/x",
                    "digest": "sha256:not-hex"
                }
            ]
        });
        fs::write(&snap, serde_json::to_vec(&json).unwrap()).unwrap();
        let rep = inspect_snapshot(&snap, Some("ggml-org/llama.cpp"), Some("b5000")).unwrap();
        assert_eq!(rep.status, "inspected");
        assert_eq!(rep.matching_assets, 1);
        assert_eq!(rep.assets[0].sha256.as_deref(), Some(digest_hex.as_str()));
        assert!(rep.assets[1].sha256.is_none());
        assert!(!rep.network_contact);
        assert!(!rep.executed);
        assert!(!rep.transfer_authorized);
        assert!(crate::present::render_runtime_release(&rep, 80).contains("b5000"));

        assert_eq!(
            inspect_snapshot(&snap, None, Some("b9999"))
                .unwrap_err()
                .code,
            "release_tag_mismatch"
        );
        assert_eq!(
            inspect_snapshot(&snap, Some("other/repo"), Some("b5000"))
                .unwrap_err()
                .code,
            "release_repo_mismatch"
        );
        assert_eq!(
            inspect_snapshot(&root.join("missing.json"), None, None)
                .unwrap_err()
                .code,
            "invalid_release_snapshot"
        );
        let bad = root.join("bad.json");
        fs::write(&bad, b"[]").unwrap();
        assert_eq!(
            inspect_snapshot(&bad, None, None).unwrap_err().code,
            "invalid_release_snapshot"
        );
        let no_tag = root.join("notag.json");
        fs::write(&no_tag, b"{}").unwrap();
        assert_eq!(
            inspect_snapshot(&no_tag, None, None).unwrap_err().code,
            "invalid_release_snapshot"
        );
        // Malformed JSON and missing/non-GitHub html_url and absent assets array.
        let malformed = root.join("malformed.json");
        fs::write(&malformed, b"{not json").unwrap();
        assert_eq!(
            inspect_snapshot(&malformed, None, None).unwrap_err().code,
            "invalid_release_snapshot"
        );
        let minimal = root.join("minimal.json");
        fs::write(
            &minimal,
            serde_json::to_vec(&serde_json::json!({
                "tag_name": "v1",
                "html_url": "https://github.com/other/repo/releases/tag/v1",
                "assets": [{"no_name": true}]
            }))
            .unwrap(),
        )
        .unwrap();
        let min_rep = inspect_snapshot(&minimal, None, None).unwrap();
        assert_eq!(min_rep.repo, "other/repo");
        assert!(min_rep.assets.is_empty());
        // Untrusted html_url or download_url fails closed.
        let evil_html = root.join("evil-html.json");
        fs::write(
            &evil_html,
            serde_json::to_vec(&serde_json::json!({
                "tag_name": "v1",
                "html_url": "https://example.invalid/owner/repo/releases/tag/v1"
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            inspect_snapshot(&evil_html, Some("owner/repo"), Some("v1"))
                .unwrap_err()
                .code,
            "invalid_release_snapshot"
        );
        let evil_asset = root.join("evil-asset.json");
        fs::write(
            &evil_asset,
            serde_json::to_vec(&serde_json::json!({
                "tag_name": "v1",
                "html_url": "https://github.com/owner/repo/releases/tag/v1",
                "assets": [{
                    "name": "a.bin",
                    "browser_download_url": "http://github.com/owner/repo/releases/download/v1/a.bin"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            inspect_snapshot(&evil_asset, Some("owner/repo"), Some("v1"))
                .unwrap_err()
                .code,
            "invalid_release_snapshot"
        );
        let bad_asset_name = root.join("bad-name.json");
        fs::write(
            &bad_asset_name,
            serde_json::to_vec(&serde_json::json!({
                "tag_name": "v1",
                "html_url": "https://github.com/owner/repo/releases/tag/v1",
                "assets": [{"name": "../evil.bin"}]
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            inspect_snapshot(&bad_asset_name, Some("owner/repo"), Some("v1"))
                .unwrap_err()
                .code,
            "invalid_release_snapshot"
        );
        assert_eq!(infer_repo_from_url("not-a-url"), None);
        assert_eq!(infer_repo_from_url("https://github.com/only-owner"), None);
        assert_eq!(
            infer_repo_from_url("https://github.com/ggml-org/llama.cpp/releases/tag/b1"),
            Some("ggml-org/llama.cpp".into())
        );
        #[cfg(unix)]
        {
            let link = root.join("sym-release.json");
            std::os::unix::fs::symlink(&snap, &link).unwrap();
            assert_eq!(
                inspect_snapshot(&link, None, None).unwrap_err().code,
                "unsafe_vault_path"
            );
        }
        // Directory snapshot fails closed.
        let dir_snap = root.join("rel-dir");
        fs::create_dir_all(&dir_snap).unwrap();
        assert_eq!(
            inspect_snapshot(&dir_snap, None, None).unwrap_err().code,
            "invalid_release_snapshot"
        );
        // Exercise asset_matches_host non-matching and alternate host token branches.
        assert!(!asset_matches_host("totally-unrelated.bin"));
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            assert!(asset_matches_host("llama-linux-x86_64.tar.gz"));
            assert!(asset_matches_host("llama-ubuntu-amd64.tar.gz"));
        }
        // Additional repo/tag validation branches and oversized snapshot rejection.
        for (repo, tag) in [
            ("/b", "v1"),
            (&format!("{}/b", "a".repeat(101)), "v1"),
            ("./b", "v1"),
            ("../b", "v1"),
            ("a/.", "v1"),
            ("a/..", "v1"),
            ("a/b/c", "v1"),
            ("a/b", "v1\\x"),
            ("a/b", "v1\nx"),
            ("a/b", &"x".repeat(129)),
            ("a/b", "v1\tv2"),
            ("a/b", "v1\x07"),
            ("a/b", "v1?per_page=1"),
            ("a/b", "v1#frag"),
            ("a/b", "v1%2f.."),
            ("a/b", "v1@x"),
            ("a/b", "v1:2"),
        ] {
            assert!(preview(repo, tag).is_err(), "{repo} / {tag}");
        }
        assert!(inspect_live(Some("socks5://127.0.0.1:9"), "ggml-org/llama.cpp", "b5000").is_err());
        assert_eq!(infer_repo_from_url("https://github.com/a/"), None);
        assert_eq!(infer_repo_from_url("https://github.com//b"), None);
        let huge = root.join("huge.json");
        fs::write(&huge, vec![b' '; (RELEASE_JSON_CAP + 1) as usize]).unwrap();
        assert_eq!(
            inspect_snapshot(&huge, None, None).unwrap_err().code,
            "invalid_release_snapshot"
        );
        // Missing html_url, missing prerelease, missing size, missing assets.
        let bare = root.join("bare.json");
        fs::write(&bare, br#"{"tag_name":"v2","assets":[{"name":"x.bin"}]}"#).unwrap();
        let bare_rep = inspect_snapshot(&bare, None, Some("v2")).unwrap();
        assert_eq!(bare_rep.assets.len(), 1);
        assert_eq!(bare_rep.assets[0].size_bytes, 0);
        assert!(!bare_rep.prerelease);
        let no_assets = root.join("no-assets.json");
        fs::write(&no_assets, br#"{"tag_name":"v3"}"#).unwrap();
        assert_eq!(
            inspect_snapshot(&no_assets, Some("o/r"), Some("v3"))
                .unwrap_err()
                .code,
            "release_repo_mismatch"
        );
        assert_eq!(
            inspect_snapshot(&no_assets, None, Some("v3")).unwrap().repo,
            "unknown/unknown"
        );
        for bad_url in [
            "not-a-url",
            "https://user:pass@github.com/o/r",
            "https://:pass@github.com/o/r",
            "https://github.com:8443/o/r",
            "https://github.com/o/r#frag",
        ] {
            assert_eq!(
                validate_github_https_url(bad_url, "html_url")
                    .unwrap_err()
                    .code,
                "invalid_release_snapshot",
                "{bad_url}"
            );
        }
        assert!(
            validate_github_https_url(
                "https://objects.githubusercontent.com/a",
                "browser_download_url"
            )
            .is_ok()
        );
        assert!(preview("a/b", ".").is_err());
        for bad_name in ["", "a/b", "a\\b", "evil\nname.bin"] {
            let bad_ctrl_name = root.join("bad-ctrl.json");
            fs::write(
                &bad_ctrl_name,
                serde_json::to_vec(&serde_json::json!({
                    "tag_name": "v1",
                    "html_url": "https://github.com/o/r/releases/tag/v1",
                    "assets": [{"name": bad_name}]
                }))
                .unwrap(),
            )
            .unwrap();
            assert_eq!(
                inspect_snapshot(&bad_ctrl_name, Some("o/r"), Some("v1"))
                    .unwrap_err()
                    .code,
                "invalid_release_snapshot",
                "{bad_name:?}"
            );
        }
    }
}
