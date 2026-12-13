//! The installer's native archive and checksum contract.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256, Sha512};

use crate::archive::{TarEntry, ZipEntry, tar_gz, zip};
use crate::{Result, io};

/// The installers refuse a larger entry; packaging refuses it first.
pub const ENTRY_LIMIT: u64 = 128 * 1024 * 1024;

/// Reported only when the asset name is already taken, never for other failures.
pub const ALREADY_EXISTS: &str = "release asset already exists; refusing to replace it";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn sha512(bytes: &[u8]) -> String {
    hex(&Sha512::digest(bytes))
}

/// Release tags: `v` plus a SemVer core and optional pre-release, no build metadata.
pub fn valid_tag(tag: &str) -> bool {
    fn number(part: &str) -> bool {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    }
    fn identifier(part: &str) -> bool {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (number(part) || part.bytes().any(|b| !b.is_ascii_digit()))
    }
    let Some(rest) = tag.strip_prefix('v') else {
        return false;
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| number(part))
        && pre.is_none_or(|pre| pre.split('.').all(identifier))
}

pub fn valid_asset_name(name: &str) -> bool {
    let Some(stem) = name
        .strip_suffix(".zip")
        .or_else(|| name.strip_suffix(".tar.gz"))
    else {
        return false;
    };
    stem.strip_prefix("modelprepper-v").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

/// Parse `<hex>  <asset>` lines; reject malformed or duplicate entries.
pub fn parse_sums(text: &str, hex_len: usize) -> Option<BTreeMap<String, String>> {
    let mut entries = BTreeMap::new();
    for line in text.lines() {
        let (digest, name) = line.split_once("  ")?;
        let lower_hex = digest.len() == hex_len
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !lower_hex || !valid_asset_name(name) || entries.contains_key(name) {
            return None;
        }
        entries.insert(name.to_owned(), digest.to_owned());
    }
    Some(entries)
}

pub fn render_sums(entries: &BTreeMap<String, String>) -> String {
    entries
        .iter()
        .map(|(name, digest)| format!("{digest}  {name}\n"))
        .collect()
}

pub fn native_target() -> Result<String> {
    let cpu = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return Err("this native platform is not supported".into()),
    };
    let suffix = match std::env::consts::OS {
        "windows" if cpu == "x86_64" => "pc-windows-msvc",
        "macos" if cpu == "aarch64" => "apple-darwin",
        "linux" => "unknown-linux-gnu",
        _ => return Err("this native platform is not supported".into()),
    };
    Ok(format!("{cpu}-{suffix}"))
}

pub fn package(binary: &Path, version: &str, output: &Path) -> Result<(PathBuf, String)> {
    if !valid_tag(version) {
        return Err("version must be a release tag such as v0.2.0".into());
    }
    let binary = fs::canonicalize(binary).map_err(io(binary.display()))?;
    let observed = Command::new(&binary)
        .arg("--version")
        .output()
        .map_err(io(binary.display()))?;
    if !observed.status.success()
        || String::from_utf8_lossy(&observed.stdout).trim()
            != format!("modelprepper {}", &version[1..])
    {
        return Err("native binary version differs from release tag".into());
    }
    let data = fs::read(&binary).map_err(io(binary.display()))?;
    if data.len() as u64 > ENTRY_LIMIT {
        return Err("native executable exceeds the 128 MiB installer limit".into());
    }
    let license = fs::read(crate::root().join("LICENSE")).map_err(io("LICENSE"))?;
    let windows = cfg!(windows);
    let name = format!(
        "modelprepper-{version}-{}{}",
        native_target()?,
        if windows { ".zip" } else { ".tar.gz" }
    );
    let bytes = if windows {
        zip(&[
            ZipEntry {
                name: "modelprepper.exe",
                data: &data,
                mode: 0o100755,
                deflate: true,
            },
            ZipEntry {
                name: "LICENSE",
                data: &license,
                mode: 0o100644,
                deflate: true,
            },
        ])
    } else {
        tar_gz(vec![
            TarEntry::file("modelprepper", &data, 0o755),
            TarEntry::file("LICENSE", &license, 0o644),
        ])
        .map_err(io("archive"))?
    };
    write_asset(output, name, &bytes)
}

pub(crate) fn write_asset(output: &Path, name: String, bytes: &[u8]) -> Result<(PathBuf, String)> {
    fs::create_dir_all(output).map_err(io(output.display()))?;
    let archive = output.join(&name);
    // Exclusive creation never replaces bytes under an existing asset name.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&archive)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("{}: {ALREADY_EXISTS}", archive.display())
            } else {
                format!("{}: {error}", archive.display())
            }
        })?;
    file.write_all(bytes).map_err(io(archive.display()))?;
    file.sync_all().map_err(io(archive.display()))?;
    let digest = sha256(bytes);
    for (manifest_name, hex_len, value) in [
        ("SHA256SUMS", 64, digest.clone()),
        ("SHA512SUMS", 128, sha512(bytes)),
    ] {
        let manifest = output.join(manifest_name);
        let mut entries = if manifest.exists() {
            let text = fs::read_to_string(&manifest).map_err(io(manifest.display()))?;
            parse_sums(&text, hex_len).ok_or("existing release checksum manifest is invalid")?
        } else {
            BTreeMap::new()
        };
        entries.insert(name.clone(), value);
        fs::write(&manifest, render_sums(&entries)).map_err(io(manifest.display()))?;
    }
    Ok((archive, digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_tags_follow_semver_without_build_metadata() {
        for good in [
            "v0.2.0",
            "v10.0.1",
            "v1.2.3-rc.1",
            "v1.2.3-alpha",
            "v1.2.3-0",
            "v1.2.3-x-y.7a",
        ] {
            assert!(valid_tag(good), "{good}");
        }
        for bad in [
            "0.2.0",
            "v01.2.3",
            "v1.2",
            "v1.2.3.4",
            "v1.2.3-",
            "v1.2.3-01",
            "v1.2.3-a..b",
            "v1.2.3+build",
            "v1.2.3-rc/1",
            "bad/version",
            "",
        ] {
            assert!(!valid_tag(bad), "{bad}");
        }
    }

    #[test]
    fn checksum_lines_are_strict() {
        let line = format!(
            "{}  modelprepper-v1.0.0-aarch64-apple-darwin.tar.gz\n",
            "a".repeat(64)
        );
        assert_eq!(parse_sums(&line, 64).unwrap().len(), 1);
        assert!(parse_sums(&line.repeat(2), 64).is_none());
        assert!(parse_sums(&line.replace('a', "A"), 64).is_none());
        assert!(parse_sums(&line, 128).is_none());
        assert!(parse_sums(&format!("{}  other.zip", "a".repeat(64)), 64).is_none());
        assert!(parse_sums(&format!("{} modelprepper-v1.zip", "a".repeat(64)), 64).is_none());
        let entries = parse_sums(&line, 64).unwrap();
        assert_eq!(render_sums(&entries), line);
    }
}
