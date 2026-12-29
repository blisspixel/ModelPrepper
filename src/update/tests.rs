use super::*;
use crate::fixture::{Server, response};
use sha2::{Digest, Sha256, Sha512};
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn release_json(tag: &str, prerelease: bool, draft: bool) -> Vec<u8> {
    serde_json::json!({
        "tag_name": tag,
        "html_url": format!("https://github.com/blisspixel/ModelPrepper/releases/tag/{tag}"),
        "prerelease": prerelease,
        "draft": draft
    })
    .to_string()
    .into_bytes()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

fn sha512_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha512::digest(bytes))
}

fn create_test_archive(dir: &Path, target: PlatformTarget, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let staging = dir.join(format!("archive-src-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging).unwrap();
    for (name, bytes) in entries {
        fs::write(staging.join(name), bytes).unwrap();
    }
    let archive = dir.join(format!("archive-{}.{}", Uuid::new_v4(), target.archive_ext));
    if target.archive_ext == "zip" {
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$src = [IO.Path]::GetFullPath($env:MP_SRC)
$out = [IO.Path]::GetFullPath($env:MP_OUT)
[IO.Compression.ZipFile]::CreateFromDirectory($src, $out)
"#;
        let output = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .env("MP_SRC", &staging)
            .env("MP_OUT", &archive)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "zip helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    } else {
        let mut command = Command::new("tar");
        command.arg("-czf").arg(&archive).arg("-C").arg(&staging);
        for (name, _) in entries {
            command.arg(name);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "tar helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::read(&archive).unwrap()
}

fn canonical_tempdir() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    (dir, root)
}

fn ok_verify(_binary: &Path, _expected: &str) -> Result<()> {
    Ok(())
}

#[test]
fn already_current_and_check_only_do_not_download_or_mutate() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"existing-binary").unwrap();

    // Already current
    let server = Server::new(vec![response(
        200,
        "",
        &release_json("v0.2.0", false, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let mut confirm = |_prompt: &str| panic!("already current should not prompt");
    let report = run_update_with(
        &UpdateOptions::default(),
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /repos/blisspixel/ModelPrepper/releases/latest "));
    assert!(
        requests[0]
            .to_ascii_lowercase()
            .contains("user-agent: modelprepper\r\n")
    );
    assert_eq!(report.status, "up_to_date");
    assert!(!report.update_available);
    assert!(!report.updated);
    assert!(report.network_contact);
    assert_eq!(fs::read(&installed).unwrap(), b"existing-binary");

    // Update available with --check
    let server = Server::new(vec![response(
        200,
        "",
        &release_json("v0.3.0", false, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let report = run_update_with(
        &UpdateOptions {
            check: true,
            yes: false,
            version: None,
            ..Default::default()
        },
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert_eq!(report.status, "update_available");
    assert!(report.update_available);
    assert!(!report.updated);
    assert_eq!(report.current_version, "0.2.0");
    assert_eq!(report.target_version.as_deref(), Some("0.3.0"));
    assert_eq!(
        report.release_url.as_deref(),
        Some("https://github.com/blisspixel/ModelPrepper/releases/tag/v0.3.0")
    );
    assert_eq!(fs::read(&installed).unwrap(), b"existing-binary");
}

#[test]
fn verified_update_installs_binary_and_license_and_cleans_stale_backups() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let install_dir = root.join("bin");
    fs::create_dir_all(&install_dir).unwrap();
    let installed = install_dir.join(target.binary_name);
    fs::write(&installed, b"old-binary").unwrap();
    #[cfg(windows)]
    let stale = {
        let path = install_dir.join(format!(".modelprepper-old-{}.exe", Uuid::new_v4()));
        fs::write(&path, b"stale").unwrap();
        path
    };

    let archive = create_test_archive(
        &root,
        target,
        &[
            (target.binary_name, b"new-verified-binary"),
            ("LICENSE", b"MIT License"),
        ],
    );
    let digest = sha256_hex(&archive);
    let digest512 = sha512_hex(&archive);
    let asset = target.asset_name("v0.2.0");
    let sums = format!("{digest}  {asset}\n");
    let sums512 = format!("{digest512}  {asset}\n");

    let server = Server::new(vec![
        response(200, "", &release_json("v0.2.0", false, false)),
        response(200, "", sums.as_bytes()),
        response(200, "", sums512.as_bytes()),
        response(200, "", &archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let mut prompted = false;
    let mut confirm = |prompt: &str| {
        prompted = true;
        assert!(prompt.contains("0.1.0 -> 0.2.0"), "{prompt}");
        assert!(prompt.contains(&asset), "{prompt}");
        Ok(true)
    };
    let report = run_update_with(
        &UpdateOptions::default(),
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), 4);
    assert!(prompted);
    assert_eq!(report.status, "updated");
    assert!(report.updated);
    assert_eq!(report.sha256.as_deref(), Some(digest.as_str()));
    assert_eq!(report.sha512.as_deref(), Some(digest512.as_str()));
    assert_eq!(fs::read(&installed).unwrap(), b"new-verified-binary");
    assert_eq!(
        fs::read(install_dir.join("modelprepper.LICENSE")).unwrap(),
        b"MIT License"
    );
    #[cfg(windows)]
    assert!(!stale.exists());
}

#[test]
fn update_rejects_nonregular_destinations_before_publishing_either_file() {
    let (_dir, root) = canonical_tempdir();
    let install = root.join("bin");
    fs::create_dir(&install).unwrap();
    let executable = install.join("modelprepper");
    let license = install.join("modelprepper.LICENSE");
    let new_bin = root.join("new");
    let new_license = root.join("license");
    fs::write(&new_bin, b"new executable").unwrap();
    fs::write(&new_license, b"new license").unwrap();

    for (invalid, retained) in [(&license, &executable), (&executable, &license)] {
        fs::create_dir(invalid).unwrap();
        fs::write(retained, b"previous").unwrap();
        let error = install_verified_files(&new_bin, &new_license, &executable).unwrap_err();
        assert_eq!(error.code, "update_io_failed");
        assert!(invalid.is_dir());
        assert_eq!(fs::read(retained).unwrap(), b"previous");
        assert_eq!(fs::read_dir(&install).unwrap().count(), 2);
        fs::remove_file(retained).unwrap();
        fs::remove_dir(invalid).unwrap();
    }
    assert!(validate_install_destination(&license).is_err());
}

#[test]
fn failed_publication_restores_previous_license_or_absence_and_allows_retry() {
    let (_dir, root) = canonical_tempdir();
    let staged = root.join("staged");
    let license = root.join("modelprepper.LICENSE");
    for previous in [false, true] {
        if previous {
            fs::write(&license, b"previous").unwrap();
        }
        fs::write(&staged, b"new").unwrap();
        let error = publish_with_rollback(&staged, &license, || {
            assert_eq!(fs::read(&license).unwrap(), b"new");
            Err(io::Error::other("executable replacement failed"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "executable replacement failed");
        assert_eq!(fs::read_dir(&root).unwrap().count(), usize::from(previous));
        if previous {
            assert_eq!(fs::read(&license).unwrap(), b"previous");
        } else {
            assert!(!license.exists());
        }
    }
    // A failure during the initial rename must also recover the old file.
    assert!(publish_with_rollback(&staged, &license, || panic!("not published")).is_err());
    assert_eq!(fs::read(&license).unwrap(), b"previous");
    fs::write(&staged, b"retry").unwrap();
    publish_with_rollback(&staged, &license, || Ok(())).unwrap();
    assert_eq!(fs::read(&license).unwrap(), b"retry");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn failed_restore_preserves_and_names_the_manual_recovery_file() {
    let (_dir, root) = canonical_tempdir();
    let staged = root.join("staged");
    let installed = root.join("modelprepper.exe");
    fs::write(&installed, b"previous").unwrap();
    fs::write(&staged, b"replacement").unwrap();
    let error = publish_with_rollback(&staged, &installed, || {
        fs::remove_file(&installed).unwrap();
        fs::create_dir(&installed).unwrap();
        Err(io::Error::other("cannot finish"))
    })
    .unwrap_err();
    cleanup_stale_backups(&root, &installed);
    let backup = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_file())
        .unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"previous");
    assert!(error.to_string().contains(&backup.display().to_string()));
    assert!(installed.is_dir());
}

#[test]
fn cleanup_only_removes_generated_old_images_and_skips_the_destination() {
    let (_dir, root) = canonical_tempdir();
    let generated = || root.join(format!(".modelprepper-old-{}.exe", Uuid::new_v4()));
    let old = generated();
    let current = generated();
    let personal = root.join(".modelprepper-old-personal.exe");
    let other = root.join(".modelprepper-old-00000000-0000-0000-0000-000000000000.exe");
    for file in [&old, &current, &personal, &other] {
        fs::write(file, b"saved").unwrap();
    }
    cleanup_stale_backups(&root, &current);
    assert!(!old.exists());
    for file in [&current, &personal, &other] {
        assert_eq!(fs::read(file).unwrap(), b"saved");
    }
}

#[test]
fn cancelled_install_and_failed_verification_leave_existing_binary_unchanged() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"keep-me-intact").unwrap();

    // Cancelled by confirmation
    let server = Server::new(vec![response(
        200,
        "",
        &release_json("v0.2.0", false, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let mut decline = |_prompt: &str| Ok(false);
    let cancelled = run_update_with(
        &UpdateOptions::default(),
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut decline,
        &ok_verify,
    )
    .unwrap();
    server.finish();
    assert_eq!(cancelled.status, "cancelled");
    assert!(!cancelled.updated);
    assert!(cancelled.update_available);
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");

    // Failed SHA-256 verification (legacy tag without SHA512SUMS -> 404)
    let archive = create_test_archive(
        &root,
        target,
        &[(target.binary_name, b"tampered"), ("LICENSE", b"MIT")],
    );
    let asset = target.asset_name("v0.2.0");
    let bad_sums = format!("{}  {asset}\n", "0".repeat(64));
    let server = Server::new(vec![
        response(200, "", &release_json("v0.2.0", false, false)),
        response(200, "", bad_sums.as_bytes()),
        response(404, "", b""),
        response(200, "", &archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let mut accept = |_prompt: &str| Ok(true);
    let error = run_update_with(
        &UpdateOptions {
            check: false,
            yes: true,
            version: None,
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut accept,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "checksum_mismatch");
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");

    // Failed SHA-512 verification when SHA512SUMS is published
    let digest = sha256_hex(&archive);
    let good_sums = format!("{digest}  {asset}\n");
    let bad_sums512 = format!("{}  {asset}\n", "0".repeat(128));
    let server = Server::new(vec![
        response(200, "", &release_json("v0.2.0", false, false)),
        response(200, "", good_sums.as_bytes()),
        response(200, "", bad_sums512.as_bytes()),
        response(200, "", &archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let error = run_update_with(
        &UpdateOptions {
            check: false,
            yes: true,
            version: None,
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut accept,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "checksum_mismatch");
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");

    // Failed binary --version verification
    let server = Server::new(vec![
        response(200, "", &release_json("v0.2.0", false, false)),
        response(200, "", good_sums.as_bytes()),
        response(404, "", b""),
        response(200, "", &archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let fail_version = |_binary: &Path, _expected: &str| {
        Err(Error::new(
            "version_mismatch",
            "extracted binary version does not match release tag",
        ))
    };
    let error = run_update_with(
        &UpdateOptions {
            check: false,
            yes: true,
            version: None,
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut accept,
        &fail_version,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "version_mismatch");
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");

    // Extra archive entry rejected
    let extra_archive = create_test_archive(
        &root,
        target,
        &[
            (target.binary_name, b"bin"),
            ("LICENSE", b"MIT"),
            ("extra.txt", b"unexpected"),
        ],
    );
    let extra_sums = format!("{}  {asset}\n", sha256_hex(&extra_archive));
    let server = Server::new(vec![
        response(200, "", &release_json("v0.2.0", false, false)),
        response(200, "", extra_sums.as_bytes()),
        response(404, "", b""),
        response(200, "", &extra_archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let error = run_update_with(
        &UpdateOptions {
            check: false,
            yes: true,
            version: None,
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut accept,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "archive_invalid");
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");
}

#[test]
fn prerelease_and_preview_tags_stay_separate_from_latest() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"current").unwrap();
    let mut confirm = |_prompt: &str| Ok(true);

    for (tag, pre, draft, expected_code) in [
        ("v0.2.0-rc.1", true, false, "prerelease_rejected"),
        ("v0.2.0-preview.1", false, false, "prerelease_rejected"),
        ("v0.1.0", false, false, "prerelease_rejected"),
        ("v0.2.0", false, true, "release_unavailable"),
    ] {
        let server = Server::new(vec![response(200, "", &release_json(tag, pre, draft))]);
        let base = Url::parse(&server.origin).unwrap();
        let http = ReleaseHttp::fixture(&server.origin, "0.0.9");
        let error = run_update_with(
            &UpdateOptions {
                check: true,
                yes: false,
                version: None,
                ..Default::default()
            },
            "0.0.9",
            &installed,
            target,
            &base,
            &base,
            &http,
            &mut confirm,
            &ok_verify,
        )
        .unwrap_err();
        server.finish();
        assert_eq!(error.code, expected_code, "tag {tag}");
    }

    // Explicit --version allows inspecting a prerelease tag
    let server = Server::new(vec![response(
        200,
        "",
        &release_json("v0.2.0-rc.1", true, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let report = run_update_with(
        &UpdateOptions {
            check: true,
            yes: false,
            version: Some("v0.2.0-rc.1".into()),
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    let requests = server.finish();
    assert!(
        requests[0].starts_with("GET /repos/blisspixel/ModelPrepper/releases/tags/v0.2.0-rc.1 ")
    );
    assert_eq!(report.status, "update_available");
    assert!(report.prerelease);
    assert!(report.update_available);
}

#[test]
fn source_checkout_returns_rebuild_guidance_without_network() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"modelprepper\"\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    let exe = root.join("target/release").join(target.binary_name);
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, b"dev-binary").unwrap();

    let server = Server::new(vec![]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let mut confirm = |_prompt: &str| panic!("source checkout must not prompt");
    let report = run_update_with(
        &UpdateOptions::default(),
        "0.1.0",
        &exe,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    server.finish();
    assert_eq!(report.status, "source_checkout");
    assert!(!report.network_contact);
    assert!(!report.updated);
    assert!(
        report
            .guidance
            .as_deref()
            .unwrap()
            .contains("cargo build --locked --release")
    );
    assert_eq!(fs::read(&exe).unwrap(), b"dev-binary");
}

#[test]
fn missing_stable_release_untrusted_redirect_and_parsers_fail_closed() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"bin").unwrap();
    let mut confirm = |_prompt: &str| Ok(true);

    let server = Server::new(vec![response(404, "", b"{\"message\":\"Not Found\"}")]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let error = run_update_with(
        &UpdateOptions {
            check: true,
            yes: false,
            version: None,
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "no_stable_release");

    // Untrusted redirect fails closed
    let server = Server::new(vec![response(
        302,
        "Location: https://evil.example/release\r\n",
        b"",
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    let error = run_update_with(
        &UpdateOptions {
            check: true,
            yes: false,
            version: None,
            ..Default::default()
        },
        "0.1.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "untrusted_url");

    // Semver and checksum parsing edge cases
    assert!(
        ReleaseVersion::parse_tag("v0.2.0-rc.1").unwrap()
            < ReleaseVersion::parse_tag("v0.2.0").unwrap()
    );
    assert!(
        ReleaseVersion::parse_tag("v0.2.0-alpha.2").unwrap()
            < ReleaseVersion::parse_tag("v0.2.0-alpha.10").unwrap()
    );
    assert!(ReleaseVersion::parse_tag("0.2.0").is_err());
    assert!(ReleaseVersion::parse_tag("v01.2.0").is_err());
    assert!(ReleaseVersion::parse_tag("v0.2.0-").is_err());

    let digest = "a".repeat(64);
    assert_eq!(
        parse_sha256sums(&format!("{digest}  file.zip\n"), "file.zip").unwrap(),
        digest
    );
    assert_eq!(
        parse_sha256sums(
            &format!("{digest}  file.zip\n{digest}  file.zip\n"),
            "file.zip"
        )
        .unwrap_err()
        .code,
        "checksums_invalid"
    );
    assert_eq!(
        parse_sha256sums("BAD  file.zip\n", "file.zip")
            .unwrap_err()
            .code,
        "checksums_invalid"
    );
    assert_eq!(
        parse_sha256sums(&format!("{digest}  other.zip\n"), "file.zip")
            .unwrap_err()
            .code,
        "checksums_invalid"
    );
}

#[test]
fn release_http_and_error_paths_and_text_renderer_are_covered() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"orig").unwrap();
    let mut accept = |_prompt: &str| Ok(true);

    // Redirect to allowed origin succeeds and identity encoding is accepted.
    let server = Server::new(vec![
        response(302, "Location: /redirected\r\n", b""),
        response(
            200,
            "Content-Encoding: identity\r\n",
            &release_json("v0.2.0", false, false),
        ),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let up_to_date = run_update_with(
        &UpdateOptions {
            check: true,
            yes: false,
            version: None,
            ..Default::default()
        },
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut accept,
        &ok_verify,
    )
    .unwrap();
    server.finish();
    assert_eq!(up_to_date.status, "up_to_date");

    // Redirect limit, missing Location, compressed encoding, HTTP 500, HTTP 404 tag,
    // mismatched tag, invalid html_url, missing SHA256SUMS, missing asset.
    let cases: Vec<(UpdateOptions, Vec<Vec<u8>>, &str)> = vec![
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: None,
                ..Default::default()
            },
            (0..6)
                .map(|i| response(302, &format!("Location: /r{i}\r\n"), b""))
                .collect(),
            "redirect_limit",
        ),
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: None,
                ..Default::default()
            },
            vec![response(302, "", b"")],
            "invalid_redirect",
        ),
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: None,
                ..Default::default()
            },
            vec![response(200, "Content-Encoding: gzip\r\n", b"{}")],
            "unexpected_encoding",
        ),
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: None,
                ..Default::default()
            },
            vec![response(500, "", b"error")],
            "release_unavailable",
        ),
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: Some("v0.9.0".into()),
                ..Default::default()
            },
            vec![response(404, "", b"{}")],
            "release_not_found",
        ),
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: Some("v0.9.0".into()),
                ..Default::default()
            },
            vec![response(200, "", &release_json("v0.8.0", false, false))],
            "release_mismatch",
        ),
        (
            UpdateOptions {
                check: true,
                yes: false,
                version: None,
                ..Default::default()
            },
            vec![response(
                200,
                "",
                br#"{"tag_name":"v0.2.0","html_url":"https://evil.example/r","prerelease":false,"draft":false}"#,
            )],
            "release_invalid",
        ),
        (
            UpdateOptions {
                check: false,
                yes: true,
                version: None,
                ..Default::default()
            },
            vec![
                response(200, "", &release_json("v0.2.0", false, false)),
                response(404, "", b""),
            ],
            "checksums_unavailable",
        ),
        (
            UpdateOptions {
                check: false,
                yes: true,
                version: None,
                ..Default::default()
            },
            vec![
                response(200, "", &release_json("v0.2.0", false, false)),
                response(
                    200,
                    "",
                    format!("{}  {}\n", "a".repeat(64), target.asset_name("v0.2.0")).as_bytes(),
                ),
                response(404, "", b""),
                response(404, "", b""),
            ],
            "release_asset_unavailable",
        ),
        (
            UpdateOptions {
                check: false,
                yes: true,
                version: None,
                ..Default::default()
            },
            vec![
                response(200, "", &release_json("v0.2.0", false, false)),
                response(
                    200,
                    "",
                    format!("{}  {}\n", "a".repeat(64), target.asset_name("v0.2.0")).as_bytes(),
                ),
                response(500, "", b""),
            ],
            "checksums_unavailable",
        ),
    ];

    for (opts, responses, expected_code) in cases {
        let server = Server::new(responses);
        let base = Url::parse(&server.origin).unwrap();
        let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
        let err = run_update_with(
            &opts,
            "0.1.0",
            &installed,
            target,
            &base,
            &base,
            &http,
            &mut accept,
            &ok_verify,
        )
        .unwrap_err();
        server.finish();
        assert_eq!(err.code, expected_code, "expected {expected_code}");
    }

    // Prerelease comparison branches and Cargo target-dir detection.
    assert!(
        ReleaseVersion::parse_tag("v1.0.0-1").unwrap()
            < ReleaseVersion::parse_tag("v1.0.0-alpha").unwrap()
    );
    assert!(
        ReleaseVersion::parse_tag("v1.0.0-alpha").unwrap()
            > ReleaseVersion::parse_tag("v1.0.0-1").unwrap()
    );
    assert!(
        ReleaseVersion::parse_tag("v1.0.0-alpha").unwrap()
            < ReleaseVersion::parse_tag("v1.0.0-alpha.1").unwrap()
    );
    assert!(
        ReleaseVersion::parse_tag("v1.0.0-alpha.1").unwrap()
            > ReleaseVersion::parse_tag("v1.0.0-alpha").unwrap()
    );
    assert_eq!(
        ReleaseVersion::parse_tag("v1.0.0-alpha.1").unwrap(),
        ReleaseVersion::parse_tag("v1.0.0-alpha.1").unwrap()
    );
    let cargo_target = root.join("cargo-out");
    fs::create_dir_all(cargo_target.join("release")).unwrap();
    fs::write(cargo_target.join(".cargo-lock"), b"").unwrap();
    assert!(is_source_checkout(
        &cargo_target.join("release").join(target.binary_name)
    ));
    assert!(!is_source_checkout(&installed));

    // Verify extracted binary error path.
    assert_eq!(
        verify_extracted_binary(&root.join("missing-binary"), "0.2.0")
            .unwrap_err()
            .code,
        "version_mismatch"
    );

    // Text renderer covers all status tones, prerelease fields, and optional fields.
    for (status, prerelease, tag) in [
        ("updated", false, Some("v0.2.0")),
        ("up_to_date", false, Some("v0.2.0")),
        ("update_available", false, Some("v0.2.0")),
        ("update_available", true, Some("v0.2.0-rc.1")),
        ("update_available", true, None),
        ("source_checkout", false, None),
        ("cancelled", false, Some("v0.2.0")),
    ] {
        let sample = UpdateReport {
            schema_version: 1,
            status,
            current_version: "0.1.0".into(),
            target_version: Some("0.2.0".into()),
            target_tag: tag.map(str::to_owned),
            release_url: Some(
                "https://github.com/blisspixel/ModelPrepper/releases/tag/v0.2.0".into(),
            ),
            asset_name: Some(target.asset_name("v0.2.0")),
            sha256: Some("a".repeat(64)),
            sha512: Some("b".repeat(128)),
            update_available: status != "up_to_date",
            updated: status == "updated",
            prerelease,
            network_contact: status != "source_checkout",
            installed_path: Some(installed.clone()),
            guidance: Some("guidance".into()),
        };
        let rendered = crate::present::render_update(&sample, false, 80);
        assert!(rendered.contains(status), "{rendered}");
        assert!(rendered.contains("0.1.0"), "{rendered}");
        assert!(rendered.contains("sha512"), "{rendered}");
    }

    // URL policy, confirmation parser, version parser, and checksum edge cases.
    for ok_url in [
        "https://api.github.com/repos/blisspixel/ModelPrepper/releases/latest",
        "https://github.com/blisspixel/ModelPrepper/releases/download/v0.2.0/SHA256SUMS",
        "https://objects.githubusercontent.com/asset",
        "https://release-assets.githubusercontent.com/asset",
    ] {
        assert!(validate_release_url(&Url::parse(ok_url).unwrap(), None).is_ok());
    }
    for bad_url in [
        "http://api.github.com/repos",
        "https://evil.example/repos",
        "https://api.github.com:8443/repos",
        "https://user@api.github.com/repos",
        "https://user:pass@api.github.com/repos",
        "https://api.github.com/repos#frag",
    ] {
        assert_eq!(
            validate_release_url(&Url::parse(bad_url).unwrap(), None)
                .unwrap_err()
                .code,
            "untrusted_url"
        );
    }
    assert!(parse_confirmation("y\n"));
    assert!(parse_confirmation(" YES "));
    assert!(!parse_confirmation("n"));
    assert!(!parse_confirmation(""));
    assert!(ReleaseVersion::parse_tag("v1.2").is_err());
    assert!(ReleaseVersion::parse_tag("v1.a.0").is_err());
    assert!(ReleaseVersion::parse_tag("v999999999999999999999999.0.0").is_err());
    assert!(ReleaseVersion::parse_tag("v1.0.0-bad!").is_err());
    assert!(ReleaseVersion::parse_tag("v1.0.0-01").is_err());
    assert!(ReleaseVersion::parse_tag("v1.0.0-rc.01").is_err());
    assert!(ReleaseVersion::parse_tag("v1.0.0-0a").is_ok());

    // Multi-header Content-Encoding bypass, duplicate Location, and malicious html_url fail closed.
    let server = Server::new(vec![response(
        200,
        "Content-Encoding: identity\r\nContent-Encoding: gzip\r\n",
        &release_json("v0.2.0", false, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    assert_eq!(
        fetch_release(&base, &http, None).unwrap_err().code,
        "unexpected_encoding"
    );
    server.finish();

    let server = Server::new(vec![response(302, "Location: /a\r\nLocation: /b\r\n", b"")]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
    assert_eq!(
        fetch_release(&base, &http, None).unwrap_err().code,
        "invalid_redirect"
    );
    server.finish();

    for bad_html in [
        "http://github.com/blisspixel/ModelPrepper/releases/tag/v0.2.0",
        "https://evil.example/blisspixel/ModelPrepper/releases/tag/v0.2.0",
        "https://github.com/other/repo/releases/tag/v0.2.0",
        "https://github.com/blisspixel/ModelPrepper/releases/tag/v0.2.0\x1b[31m",
        "https://github.com:8443/blisspixel/ModelPrepper/releases/tag/v0.2.0",
        "https://user@github.com/blisspixel/ModelPrepper/releases/tag/v0.2.0",
        "https://user:pass@github.com/blisspixel/ModelPrepper/releases/tag/v0.2.0",
    ] {
        let body = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": bad_html,
            "prerelease": false,
            "draft": false
        })
        .to_string()
        .into_bytes();
        let server = Server::new(vec![response(200, "", &body)]);
        let base = Url::parse(&server.origin).unwrap();
        let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
        assert_eq!(
            fetch_release(&base, &http, None).unwrap_err().code,
            "release_invalid",
            "bad html_url {bad_html}"
        );
        server.finish();
    }
    let d512 = "b".repeat(128);
    assert_eq!(
        parse_sha512sums(&format!("\nignored line\n{d512}  f.tar.gz\n"), "f.tar.gz").unwrap(),
        d512
    );
    assert!(parse_sha512sums("short  f.tar.gz\n", "f.tar.gz").is_err());
    assert!(!is_source_checkout(Path::new("")));

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        // Real binary --version check passing and failing.
        let good_script = root.join("good-bin.sh");
        fs::write(&good_script, "#!/bin/sh\necho 'modelprepper 0.2.0'\n").unwrap();
        fs::set_permissions(&good_script, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(verify_extracted_binary(&good_script, "0.2.0").is_ok());
        assert_eq!(
            verify_extracted_binary(&good_script, "0.3.0")
                .unwrap_err()
                .code,
            "version_mismatch"
        );

        // Symlink executable and symlink ancestor are rejected.
        let real_dir = root.join("real-bin");
        fs::create_dir_all(&real_dir).unwrap();
        let link_dir = root.join("link-bin");
        symlink(&real_dir, &link_dir).unwrap();
        assert_eq!(
            validate_install_destination(&link_dir.join("modelprepper"))
                .unwrap_err()
                .code,
            "symlink_rejected"
        );
        let target_file = real_dir.join("target");
        fs::write(&target_file, b"x").unwrap();
        let link_exe = real_dir.join("modelprepper");
        symlink(&target_file, &link_exe).unwrap();
        assert_eq!(
            validate_install_destination(&link_exe).unwrap_err().code,
            "symlink_rejected"
        );

        // Corrupt tar.gz and symlink tar entry are rejected.
        let corrupt = root.join("corrupt.tar.gz");
        fs::write(&corrupt, b"not a gzip archive").unwrap();
        let out_corrupt = root.join("out-corrupt");
        fs::create_dir_all(&out_corrupt).unwrap();
        assert_eq!(
            extract_tar_gz(&corrupt, &out_corrupt, "modelprepper")
                .unwrap_err()
                .code,
            "archive_invalid"
        );
        let link_src = root.join("tar-link-src");
        fs::create_dir_all(&link_src).unwrap();
        fs::write(link_src.join("LICENSE"), b"MIT").unwrap();
        symlink("LICENSE", link_src.join("modelprepper")).unwrap();
        let link_tar = root.join("link.tar.gz");
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&link_tar)
            .arg("-C")
            .arg(&link_src)
            .args(["LICENSE", "modelprepper"])
            .status()
            .unwrap();
        assert!(status.success());
        let out_link = root.join("out-link");
        fs::create_dir_all(&out_link).unwrap();
        assert_eq!(
            extract_tar_gz(&link_tar, &out_link, "modelprepper")
                .unwrap_err()
                .code,
            "archive_invalid"
        );
        assert_eq!(
            resolve_tool(&["/definitely/missing/tar"], "tar"),
            PathBuf::from("tar")
        );
    }
}

#[test]
fn release_rate_limit_distinguishes_denials_and_only_displays_numeric_headers() {
    for (status, headers, code, hint) in [
        (
            403,
            "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 1704067200\r\n",
            "release_rate_limited",
            "2024-01-01T00:00:00Z",
        ),
        (
            429,
            "Retry-After: 120\r\n",
            "release_rate_limited",
            "120 seconds",
        ),
        (
            403,
            "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: forged\r\n",
            "release_rate_limited",
            "minute",
        ),
        (403, "", "release_unavailable", "HTTP 403"),
    ] {
        let server = Server::new(vec![response(status, headers, b"forged")]);
        let base = Url::parse(&server.origin).unwrap();
        let http = ReleaseHttp::fixture(&server.origin, "0.1.0");
        let error = fetch_release(&base, &http, None).unwrap_err();
        assert_eq!(error.code, code);
        assert!(error.message.contains(hint));
        assert!(!error.message.contains("forged"));
        server.finish();
    }
}

#[test]
fn desktop_apply_steps_name_each_package_without_replacing_the_install() {
    for (triple, ext, marker) in [
        (
            "x86_64-unknown-linux-gnu",
            "tar.gz",
            "start modelprepper-desktop",
        ),
        (
            "aarch64-unknown-linux-gnu",
            "tar.gz",
            "start modelprepper-desktop",
        ),
        ("aarch64-apple-darwin", "tar.gz", "ModelPrepper.app"),
        ("x86_64-pc-windows-msvc", "zip", "modelprepper-desktop.exe"),
    ] {
        let guidance = desktop_apply_guidance(PlatformTarget {
            triple,
            archive_ext: ext,
            binary_name: "modelprepper-desktop",
        });
        assert!(guidance.contains(marker), "{triple}: {guidance}");
        assert!(guidance.contains("was not changed"), "{triple}");
        assert!(guidance.contains("Checksums matched"), "{triple}");
    }
}

fn desktop_options(
    preview: bool,
    check: bool,
    version: Option<String>,
    destination: Option<PathBuf>,
) -> UpdateOptions {
    UpdateOptions {
        check,
        yes: !check,
        version,
        product: UpdateProduct::Desktop,
        preview,
        destination,
    }
}

fn release_list(items: &[(&str, bool, bool)]) -> Vec<u8> {
    let values: Vec<_> = items
        .iter()
        .map(|(tag, prerelease, draft)| {
            serde_json::json!({
                "tag_name": tag,
                "html_url": format!("https://github.com/blisspixel/ModelPrepper/releases/tag/{tag}"),
                "prerelease": prerelease,
                "draft": draft
            })
        })
        .collect();
    serde_json::to_vec(&values).unwrap()
}

#[test]
fn desktop_preview_check_selects_newest_preview_without_downloading() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"existing-binary").unwrap();
    let server = Server::new(vec![response(
        200,
        "",
        &release_list(&[
            ("v0.9.0", false, false),
            ("v0.5.0", true, true),
            ("v0.3.0", true, false),
            ("v0.4.0", true, false),
            ("not-a-tag", true, false),
        ]),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let mut confirm = |_prompt: &str| panic!("check must not prompt");
    let report = run_update_with(
        &desktop_options(true, true, None, None),
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("/repos/blisspixel/ModelPrepper/releases?per_page=20 "));
    assert_eq!(report.status, "update_available");
    assert!(report.prerelease);
    assert!(!report.updated);
    assert_eq!(report.target_tag.as_deref(), Some("v0.4.0"));
    let asset = target.named_asset("v0.4.0", UpdateProduct::Desktop);
    assert_eq!(report.asset_name.as_deref(), Some(asset.as_str()));
    assert!(asset.contains("-desktop-"));
    assert_eq!(fs::read(&installed).unwrap(), b"existing-binary");
}

#[test]
fn desktop_stable_channel_rejects_a_prerelease_latest_release() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"existing-binary").unwrap();
    let server = Server::new(vec![response(
        200,
        "",
        &release_json("v0.3.0", true, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let mut confirm = |_prompt: &str| panic!("stable rejection must not prompt");
    let error = run_update_with(
        &desktop_options(false, true, None, None),
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "prerelease_rejected");
    assert_eq!(fs::read(&installed).unwrap(), b"existing-binary");
}

#[test]
fn desktop_verified_archive_keeps_the_current_install() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join("modelprepper-desktop");
    fs::write(&installed, b"keep-me-intact").unwrap();
    let archive = b"desktop-archive-bytes";
    let asset = target.named_asset("v0.3.0", UpdateProduct::Desktop);
    let sums = format!("{}  {asset}\n", sha256_hex(archive));
    let sums512 = format!("{}  {asset}\n", sha512_hex(archive));
    let server = Server::new(vec![
        response(200, "", &release_json("v0.3.0", true, false)),
        response(200, "", sums.as_bytes()),
        response(200, "", sums512.as_bytes()),
        response(200, "", archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let destination = root.join("download");
    fs::create_dir(&destination).unwrap();
    let mut confirm = |_prompt: &str| panic!("explicit save must not prompt");
    let report = run_update_with(
        &desktop_options(
            true,
            false,
            Some("v0.3.0".into()),
            Some(destination.clone()),
        ),
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    server.finish();
    assert_eq!(report.status, "verified");
    assert!(!report.updated);
    assert_eq!(report.sha256.as_deref(), Some(sha256_hex(archive).as_str()));
    assert_eq!(report.sha512.as_deref(), Some(sha512_hex(archive).as_str()));
    let guidance = report.guidance.unwrap();
    assert!(guidance.contains("Checksums matched"));
    assert!(guidance.contains("was not changed"));
    let marker = if target.triple.contains("windows") {
        "modelprepper-desktop.exe"
    } else if target.triple.contains("apple") {
        "ModelPrepper.app"
    } else {
        "start modelprepper-desktop"
    };
    assert!(guidance.contains(marker), "{guidance}");
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");
    assert_eq!(fs::read(destination.join(&asset)).unwrap(), archive);
}

#[test]
fn desktop_checksum_mismatch_and_failed_check_leave_the_folder_empty() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"keep-me-intact").unwrap();
    let destination = root.join("download");
    fs::create_dir(&destination).unwrap();
    let asset = target.named_asset("v0.3.0", UpdateProduct::Desktop);
    let archive = b"desktop-archive-bytes";
    let bad_sums = format!("{}  {asset}\n", "0".repeat(64));
    let sums512 = format!("{}  {asset}\n", sha512_hex(archive));
    let server = Server::new(vec![
        response(200, "", &release_json("v0.3.0", true, false)),
        response(200, "", bad_sums.as_bytes()),
        response(200, "", sums512.as_bytes()),
        response(200, "", archive),
    ]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let mut confirm = |_prompt: &str| Ok(true);
    let error = run_update_with(
        &desktop_options(
            true,
            false,
            Some("v0.3.0".into()),
            Some(destination.clone()),
        ),
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap_err();
    server.finish();
    assert_eq!(error.code, "checksum_mismatch");
    assert!(fs::read_dir(&destination).unwrap().next().is_none());
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");

    let missing_sha512 = Server::new(vec![
        response(200, "", &release_json("v0.3.0", true, false)),
        response(200, "", bad_sums.as_bytes()),
        response(404, "", b""),
    ]);
    let missing_base = Url::parse(&missing_sha512.origin).unwrap();
    let missing_http = ReleaseHttp::fixture(&missing_sha512.origin, "0.2.0");
    let error = run_update_with(
        &desktop_options(
            true,
            false,
            Some("v0.3.0".into()),
            Some(destination.clone()),
        ),
        "0.2.0",
        &installed,
        target,
        &missing_base,
        &missing_base,
        &missing_http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap_err();
    let requests = missing_sha512.finish();
    assert_eq!(error.code, "checksums_unavailable");
    assert_eq!(requests.len(), 3);
    assert!(fs::read_dir(&destination).unwrap().next().is_none());

    let offline = Server::new(vec![response(500, "", b"down")]);
    let offline_base = Url::parse(&offline.origin).unwrap();
    let offline_http = ReleaseHttp::fixture(&offline.origin, "0.2.0");
    let error = run_update_with(
        &desktop_options(true, true, None, Some(destination.clone())),
        "0.2.0",
        &installed,
        target,
        &offline_base,
        &offline_base,
        &offline_http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap_err();
    offline.finish();
    assert_eq!(error.code, "release_unavailable");
    assert!(fs::read_dir(&destination).unwrap().next().is_none());
}

#[test]
fn desktop_cancelled_save_and_source_checkout_do_not_contact_or_replace() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let installed = root.join(target.binary_name);
    fs::write(&installed, b"keep-me-intact").unwrap();
    let destination = root.join("download");
    fs::create_dir(&destination).unwrap();
    let server = Server::new(vec![response(
        200,
        "",
        &release_json("v0.3.0", true, false),
    )]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let mut decline = |_prompt: &str| Ok(false);
    let mut options = desktop_options(
        true,
        false,
        Some("v0.3.0".into()),
        Some(destination.clone()),
    );
    options.yes = false;
    let report = run_update_with(
        &options,
        "0.2.0",
        &installed,
        target,
        &base,
        &base,
        &http,
        &mut decline,
        &ok_verify,
    )
    .unwrap();
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert_eq!(report.status, "cancelled");
    assert!(!report.updated);
    assert!(fs::read_dir(&destination).unwrap().next().is_none());
    assert_eq!(fs::read(&installed).unwrap(), b"keep-me-intact");

    fs::write(root.join("Cargo.toml"), "[package]\nname = \"desktop\"\n").unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    let exe = root.join("target/release/modelprepper-desktop");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, b"dev-binary").unwrap();
    let server = Server::new(vec![]);
    let base = Url::parse(&server.origin).unwrap();
    let http = ReleaseHttp::fixture(&server.origin, "0.2.0");
    let mut confirm = |_prompt: &str| panic!("source checkout must not prompt");
    let report = run_update_with(
        &desktop_options(true, false, None, Some(destination)),
        "0.2.0",
        &exe,
        target,
        &base,
        &base,
        &http,
        &mut confirm,
        &ok_verify,
    )
    .unwrap();
    server.finish();
    assert_eq!(report.status, "source_checkout");
    assert!(!report.network_contact);
    assert!(report.guidance.unwrap().contains("desktop/Cargo.toml"));
    assert_eq!(fs::read(&exe).unwrap(), b"dev-binary");
}

#[test]
fn desktop_archive_refuses_overwrite_symlinks_and_unsafe_destinations() {
    let target = PlatformTarget::current().unwrap();
    let (_dir, root) = canonical_tempdir();
    let archive = root.join("staged.archive");
    fs::write(&archive, b"new-verified-bytes").unwrap();
    let asset = target.named_asset("v0.3.0", UpdateProduct::Desktop);

    // Relative and dot-segment destination folders are rejected before touching disk.
    for bad_dir in [
        PathBuf::from("relative"),
        PathBuf::from(format!("{}{}.", root.display(), std::path::MAIN_SEPARATOR)),
        root.join("sub").join("..").join("download"),
    ] {
        let err = publish_verified_archive(&archive, &bad_dir, &asset).unwrap_err();
        assert_eq!(err.code, "invalid_output");
    }

    // Existing file at destination is never overwritten.
    let destination = root.join("download");
    fs::create_dir(&destination).unwrap();
    let existing = destination.join(&asset);
    fs::write(&existing, b"keep-existing-archive").unwrap();
    let err = publish_verified_archive(&archive, &destination, &asset).unwrap_err();
    assert_eq!(err.code, "update_destination_exists");
    assert_eq!(fs::read(&existing).unwrap(), b"keep-existing-archive");
    assert!(
        fs::read_dir(&destination)
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| e.file_name() == asset.as_str())
    );

    // Symlink/junction destination directory is rejected without writing inside target.
    let real_target = root.join("outside-target");
    fs::create_dir(&real_target).unwrap();
    let link_dir = root.join("link-dest");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real_target, &link_dir).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_dir)
            .arg(&real_target)
            .status()
            .unwrap();
        assert!(status.success(), "junction creation failed");
    }
    let err = publish_verified_archive(&archive, &link_dir, &asset).unwrap_err();
    assert_eq!(err.code, "symlink_rejected");
    assert!(fs::read_dir(&real_target).unwrap().next().is_none());

    #[cfg(unix)]
    {
        let link_dest = root.join("clean-dest");
        fs::create_dir(&link_dest).unwrap();
        let outside_file = root.join("outside.archive");
        fs::write(&outside_file, b"original-outside").unwrap();
        std::os::unix::fs::symlink(&outside_file, link_dest.join(&asset)).unwrap();
        let err = publish_verified_archive(&archive, &link_dest, &asset).unwrap_err();
        assert_eq!(err.code, "symlink_rejected");
        assert_eq!(fs::read(&outside_file).unwrap(), b"original-outside");
    }
}
