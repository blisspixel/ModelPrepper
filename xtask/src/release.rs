//! Assemble the per-platform release uploads into one checked set.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::package::{parse_sums, render_sums, sha256, sha512, valid_tag};
use crate::{Result, io};

pub fn expected_assets(tag: &str) -> BTreeSet<String> {
    [
        "x86_64-unknown-linux-gnu.tar.gz",
        "aarch64-unknown-linux-gnu.tar.gz",
        "aarch64-apple-darwin.tar.gz",
        "x86_64-pc-windows-msvc.zip",
    ]
    .into_iter()
    .flat_map(|suffix| {
        [
            format!("modelprepper-{tag}-{suffix}"),
            format!("modelprepper-{tag}-desktop-{suffix}"),
        ]
    })
    .collect()
}

pub fn assemble(tag: &str, input: &Path, output: &Path) -> Result<()> {
    if !valid_tag(tag) {
        return Err(format!("Invalid release tag: {tag}"));
    }
    let expected = expected_assets(tag);
    fs::create_dir_all(output).map_err(io(output.display()))?;
    let mut sums: [BTreeMap<String, String>; 2] = Default::default();
    let mut roots: Vec<_> = fs::read_dir(input)
        .map_err(io(input.display()))?
        .collect::<std::io::Result<_>>()
        .map_err(io(input.display()))?;
    roots.sort_by_key(std::fs::DirEntry::file_name);
    for root in roots {
        if !root.file_type().map_err(io("asset folder"))?.is_dir() {
            continue;
        }
        let mut items: Vec<_> = fs::read_dir(root.path())
            .map_err(io(root.path().display()))?
            .collect::<std::io::Result<_>>()
            .map_err(io(root.path().display()))?;
        items.sort_by_key(std::fs::DirEntry::file_name);
        for item in items {
            let name = item.file_name().to_string_lossy().into_owned();
            let manifest = match name.as_str() {
                "SHA256SUMS" => Some((0, 64)),
                "SHA512SUMS" => Some((1, 128)),
                _ => None,
            };
            if let Some((index, hex_len)) = manifest {
                let text = fs::read_to_string(item.path()).map_err(io(&name))?;
                let parsed = parse_sums(&text, hex_len)
                    .ok_or_else(|| format!("Invalid {name} in {}", root.path().display()))?;
                for (asset, digest) in parsed {
                    if !expected.contains(&asset) || sums[index].contains_key(&asset) {
                        return Err(format!(
                            "Invalid, unexpected, or duplicate {name} line: {asset}"
                        ));
                    }
                    sums[index].insert(asset, digest);
                }
            } else if expected.contains(&name) {
                let destination = output.join(&name);
                if destination.exists() {
                    return Err(format!("Duplicate asset: {name}"));
                }
                fs::copy(item.path(), &destination).map_err(io(&name))?;
            } else {
                return Err(format!("Unexpected uploaded file: {name}"));
            }
        }
    }
    let [sums256, sums512] = sums;
    let names256: BTreeSet<_> = sums256.keys().cloned().collect();
    let names512: BTreeSet<_> = sums512.keys().cloned().collect();
    if names256 != expected || names512 != expected {
        return Err(format!(
            "Expected exactly {} release archives for {tag}, found {names256:?} / {names512:?}",
            expected.len()
        ));
    }
    for (name, digest) in &sums256 {
        let asset = output.join(name);
        let data =
            fs::read(&asset).map_err(|_| format!("Missing archive for checksum entry: {name}"))?;
        if &sha256(&data) != digest {
            return Err(format!("SHA-256 mismatch while assembling {name}"));
        }
        if sha512(&data) != sums512[name] {
            return Err(format!("SHA-512 mismatch while assembling {name}"));
        }
    }
    fs::write(output.join("SHA256SUMS"), render_sums(&sums256)).map_err(io("SHA256SUMS"))?;
    fs::write(output.join("SHA512SUMS"), render_sums(&sums512)).map_err(io("SHA512SUMS"))?;
    println!(
        "Assembled {} archives and combined checksums for {tag}.",
        sums256.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(root: &Path, tag: &str) {
        for (index, name) in expected_assets(tag).into_iter().enumerate() {
            let folder = root.join(format!("release-assets-{index}"));
            fs::create_dir_all(&folder).unwrap();
            let data = format!("archive {index}");
            fs::write(folder.join(&name), &data).unwrap();
            let one = |digest: String| BTreeMap::from([(name.clone(), digest)]);
            fs::write(
                folder.join("SHA256SUMS"),
                render_sums(&one(sha256(data.as_bytes()))),
            )
            .unwrap();
            fs::write(
                folder.join("SHA512SUMS"),
                render_sums(&one(sha512(data.as_bytes()))),
            )
            .unwrap();
        }
    }

    #[test]
    fn assembles_exactly_eight_checked_cli_and_desktop_archives() {
        let dir = tempfile::tempdir().unwrap();
        let (input, output) = (dir.path().join("in"), dir.path().join("dist"));
        upload(&input, "v1.2.3");
        assemble("v1.2.3", &input, &output).unwrap();
        let expected = BTreeSet::from([
            "modelprepper-v1.2.3-aarch64-apple-darwin.tar.gz",
            "modelprepper-v1.2.3-aarch64-unknown-linux-gnu.tar.gz",
            "modelprepper-v1.2.3-x86_64-pc-windows-msvc.zip",
            "modelprepper-v1.2.3-x86_64-unknown-linux-gnu.tar.gz",
            "modelprepper-v1.2.3-desktop-aarch64-apple-darwin.tar.gz",
            "modelprepper-v1.2.3-desktop-aarch64-unknown-linux-gnu.tar.gz",
            "modelprepper-v1.2.3-desktop-x86_64-pc-windows-msvc.zip",
            "modelprepper-v1.2.3-desktop-x86_64-unknown-linux-gnu.tar.gz",
        ]);
        for (name, width) in [("SHA256SUMS", 64), ("SHA512SUMS", 128)] {
            let manifest = fs::read_to_string(output.join(name)).unwrap();
            let hashes = parse_sums(&manifest, width).unwrap();
            assert_eq!(
                hashes.keys().map(String::as_str).collect::<BTreeSet<_>>(),
                expected
            );
            for (asset, digest) in hashes {
                let bytes = fs::read(output.join(asset)).unwrap();
                assert_eq!(
                    digest,
                    if width == 64 {
                        sha256(&bytes)
                    } else {
                        sha512(&bytes)
                    }
                );
            }
        }
        assert_eq!(fs::read_dir(&output).unwrap().count(), 10);
    }

    #[test]
    fn refuses_tampered_missing_or_unexpected_uploads() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        upload(&input, "v1.2.3");
        let tampered = input
            .join("release-assets-0")
            .join(expected_assets("v1.2.3").into_iter().next().unwrap());
        fs::write(&tampered, "changed").unwrap();
        let error = assemble("v1.2.3", &input, &dir.path().join("a")).unwrap_err();
        assert!(error.contains("SHA-256 mismatch"), "{error}");

        fs::write(input.join("release-assets-0").join("notes.txt"), "x").unwrap();
        let error = assemble("v1.2.3", &input, &dir.path().join("b")).unwrap_err();
        assert!(error.contains("Unexpected uploaded file"), "{error}");

        let other = dir.path().join("other");
        upload(&other, "v1.2.3");
        fs::remove_dir_all(other.join("release-assets-3")).unwrap();
        let error = assemble("v1.2.3", &other, &dir.path().join("c")).unwrap_err();
        assert!(error.contains("Expected exactly 8"), "{error}");
        assert!(assemble("v1.2", &other, &dir.path().join("d")).is_err());
    }

    #[test]
    fn refuses_a_desktop_archive_with_an_incorrect_sha512() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        upload(&input, "v1.2.3");
        let name = "modelprepper-v1.2.3-desktop-aarch64-apple-darwin.tar.gz";
        let folder = fs::read_dir(&input)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|dir| dir.join(name).is_file())
            .unwrap();
        let hashes = BTreeMap::from([(name.to_owned(), sha512(b"wrong"))]);
        fs::write(folder.join("SHA512SUMS"), render_sums(&hashes)).unwrap();
        let error = assemble("v1.2.3", &input, &dir.path().join("dist")).unwrap_err();
        assert!(
            error.contains("SHA-512 mismatch") && error.contains(name),
            "{error}"
        );
    }
}
