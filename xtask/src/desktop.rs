//! Standalone desktop archives. The CLI installer's entry list stays unchanged.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    Result,
    archive::{TarEntry, ZipEntry, tar_gz, zip},
    io,
    package::{ENTRY_LIMIT, native_target, valid_tag, write_asset},
};

pub fn package(binary: &Path, tag: &str, output: &Path) -> Result<(PathBuf, String)> {
    if !valid_tag(tag) {
        return Err("version must be a release tag such as v0.7.0".into());
    }
    let target = native_target()?;
    let binary = fs::canonicalize(binary).map_err(io(binary.display()))?;
    let version = &tag[1..];
    // A Windows GUI process need not have stdout. Also check a deliberate
    // mismatch so a program ignoring both arguments cannot pass this check.
    let version_code = |expected: &str| {
        Command::new(&binary)
            .args(["--check-version", expected])
            .output()
            .map(|output| output.status.code())
            .map_err(io(binary.display()))
    };
    if version_code(version)? != Some(0) || version_code(&format!("{version}-mismatch"))? != Some(1)
    {
        return Err("desktop binary version differs from release tag".into());
    }
    let data = fs::read(&binary).map_err(io(binary.display()))?;
    let license = fs::read(crate::root().join("LICENSE")).map_err(io("LICENSE"))?;
    let notices = crate::notices::desktop()?;
    let (name, bytes) = archive(&target, tag, &data, &license, &notices)?;
    write_asset(output, name, &bytes)
}

const START: &str = include_str!("../../docs/start.md");

fn archive(
    target: &str,
    tag: &str,
    binary: &[u8],
    license: &[u8],
    notices: &[u8],
) -> Result<(String, Vec<u8>)> {
    for entry in [binary, license, notices, START.as_bytes()] {
        if entry.is_empty() || entry.len() as u64 > ENTRY_LIMIT {
            return Err("desktop archive entries must be nonempty and at most 128 MiB".into());
        }
    }
    let stem = format!("modelprepper-{tag}-desktop-{target}");
    if target.ends_with("-windows-msvc") {
        let bytes = zip(&[
            ZipEntry {
                name: "modelprepper-desktop.exe",
                data: binary,
                mode: 0o100755,
                deflate: true,
            },
            ZipEntry {
                name: "LICENSE",
                data: license,
                mode: 0o100644,
                deflate: true,
            },
            ZipEntry {
                name: "THIRD-PARTY-NOTICES.txt",
                data: notices,
                mode: 0o100644,
                deflate: true,
            },
            ZipEntry {
                name: "START-HERE.txt",
                data: START.as_bytes(),
                mode: 0o100644,
                deflate: true,
            },
        ]);
        return Ok((format!("{stem}.zip"), bytes));
    }
    let plist;
    let entries = if target.ends_with("-apple-darwin") {
        // Bundle versions need the numeric core, even for a prerelease tag.
        let version = tag[1..].split('-').next().unwrap();
        plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleIdentifier</key><string>org.modelprepper.desktop</string>
    <key>CFBundleName</key><string>ModelPrepper</string>
    <key>CFBundleExecutable</key><string>modelprepper-desktop</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
    <key>CFBundleVersion</key><string>{version}</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#
        );
        vec![
            TarEntry::file(
                "ModelPrepper.app/Contents/MacOS/modelprepper-desktop",
                binary,
                0o755,
            ),
            TarEntry::file(
                "ModelPrepper.app/Contents/Info.plist",
                plist.as_bytes(),
                0o644,
            ),
            TarEntry::file(
                "ModelPrepper.app/Contents/Resources/LICENSE",
                license,
                0o644,
            ),
            TarEntry::file(
                "ModelPrepper.app/Contents/Resources/THIRD-PARTY-NOTICES.txt",
                notices,
                0o644,
            ),
            TarEntry::file(
                "ModelPrepper.app/Contents/Resources/START-HERE.txt",
                START.as_bytes(),
                0o644,
            ),
        ]
    } else {
        vec![
            TarEntry::file("modelprepper-desktop", binary, 0o755),
            TarEntry::file("LICENSE", license, 0o644),
            TarEntry::file("THIRD-PARTY-NOTICES.txt", notices, 0o644),
            TarEntry::file("START-HERE.txt", START.as_bytes(), 0o644),
        ]
    };
    Ok((
        format!("{stem}.tar.gz"),
        tar_gz(entries).map_err(io("desktop archive"))?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn unix_desktop_layouts_preserve_executable_mode_and_notices() {
        for cpu in [
            "aarch64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ] {
            let (name, bytes) =
                archive(cpu, "v0.7.0-rc.1", b"bin", b"license", b"notices").unwrap();
            assert_eq!(
                name,
                format!("modelprepper-v0.7.0-rc.1-desktop-{cpu}.tar.gz")
            );
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..]));
            let mut entries = tar.entries().unwrap().map(|entry| {
                let mut entry = entry.unwrap();
                let mut text = String::new();
                entry.read_to_string(&mut text).unwrap();
                assert!(entry.header().entry_type().is_file());
                (
                    String::from_utf8(entry.path_bytes().into_owned()).unwrap(),
                    entry.header().mode().unwrap(),
                    text,
                )
            });
            let (exe, resources) = if cpu.ends_with("-apple-darwin") {
                (
                    "ModelPrepper.app/Contents/MacOS/modelprepper-desktop",
                    "ModelPrepper.app/Contents/Resources/",
                )
            } else {
                ("modelprepper-desktop", "")
            };
            assert_eq!(entries.next().unwrap(), (exe.into(), 0o755, "bin".into()));
            if !resources.is_empty() {
                let (path, mode, xml) = entries.next().unwrap();
                assert_eq!(path, "ModelPrepper.app/Contents/Info.plist");
                assert_eq!(mode, 0o644);
                assert!(xml.contains(
                    "<key>CFBundleExecutable</key><string>modelprepper-desktop</string>"
                ));
                assert!(
                    xml.contains("<key>CFBundleShortVersionString</key><string>0.7.0</string>")
                );
                assert!(xml.contains("org.modelprepper.desktop"));
            }
            for (file, text) in [
                ("LICENSE", "license"),
                ("THIRD-PARTY-NOTICES.txt", "notices"),
                ("START-HERE.txt", START),
            ] {
                assert_eq!(
                    entries.next().unwrap(),
                    (format!("{resources}{file}"), 0o644, text.into())
                );
            }
            assert!(entries.next().is_none());
        }
    }

    #[test]
    fn windows_desktop_has_its_own_executable_and_both_notices() {
        let target = "x86_64-pc-windows-msvc";
        assert!(archive(target, "v0.7.0", b"bin", b"license", b"").is_err());
        let (name, bytes) = archive(target, "v0.7.0", b"bin", b"license", b"notices").unwrap();
        assert_eq!(
            name,
            "modelprepper-v0.7.0-desktop-x86_64-pc-windows-msvc.zip"
        );
        let end = &bytes[bytes.len() - 22..];
        assert_eq!(&end[..4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes(end[10..12].try_into().unwrap()), 4);
        let mut index = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        for name in [
            "modelprepper-desktop.exe",
            "LICENSE",
            "THIRD-PARTY-NOTICES.txt",
            "START-HERE.txt",
        ] {
            let entry = &bytes[index..];
            assert_eq!(&entry[..4], b"PK\x01\x02");
            let len = u16::from_le_bytes(entry[28..30].try_into().unwrap()) as usize;
            assert_eq!(&entry[46..46 + len], name.as_bytes());
            index += 46 + len;
        }
    }
}
