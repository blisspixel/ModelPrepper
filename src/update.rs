//! User-run release update check and verified native archive installation.
//! Contacts GitHub Releases only when invoked by the user. Never runs in the
//! background, sends no telemetry, and writes no log files.
use crate::{Error, Result, buffers::APPLICATION_READ_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::cmp::Ordering;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(not(windows))]
use std::process::Stdio;
use tempfile::Builder as TempBuilder;
use url::Url;
use uuid::Uuid;

pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const DEFAULT_DOWNLOAD_BASE: &str = "https://github.com";
const REPO_SLUG: &str = "blisspixel/ModelPrepper";
const MAX_RELEASE_JSON_BYTES: u64 = 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 256 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 134_217_728;
const PREVIEW_ONLY_TAG: &str = "v0.1.0";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateProduct {
    #[default]
    Cli,
    Desktop,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateOptions {
    pub check: bool,
    pub yes: bool,
    pub version: Option<String>,
    pub product: UpdateProduct,
    /// When true, select the newest preview release instead of the stable latest release.
    pub preview: bool,
    /// Folder that receives a verified desktop archive. The running program is not replaced.
    pub destination: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub current_version: String,
    pub target_version: Option<String>,
    pub target_tag: Option<String>,
    pub release_url: Option<String>,
    pub asset_name: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    pub update_available: bool,
    pub updated: bool,
    pub prerelease: bool,
    pub network_contact: bool,
    pub installed_path: Option<PathBuf>,
    pub guidance: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlatformTarget {
    pub triple: &'static str,
    pub archive_ext: &'static str,
    pub binary_name: &'static str,
}

impl PlatformTarget {
    pub(crate) fn current() -> Result<Self> {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Ok(Self {
                triple: "x86_64-pc-windows-msvc",
                archive_ext: "zip",
                binary_name: "modelprepper.exe",
            })
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            Ok(Self {
                triple: "x86_64-unknown-linux-gnu",
                archive_ext: "tar.gz",
                binary_name: "modelprepper",
            })
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            Ok(Self {
                triple: "aarch64-unknown-linux-gnu",
                archive_ext: "tar.gz",
                binary_name: "modelprepper",
            })
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Ok(Self {
                triple: "aarch64-apple-darwin",
                archive_ext: "tar.gz",
                binary_name: "modelprepper",
            })
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "aarch64"),
        )))]
        {
            Err(Error::new(
                "unsupported_platform",
                format!(
                    "native release updates are not qualified for {}/{}",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            ))
        }
    }

    #[cfg(test)]
    pub(crate) fn asset_name(&self, tag: &str) -> String {
        self.named_asset(tag, UpdateProduct::Cli)
    }

    pub(crate) fn named_asset(&self, tag: &str, product: UpdateProduct) -> String {
        match product {
            UpdateProduct::Cli => {
                format!("modelprepper-{tag}-{}.{}", self.triple, self.archive_ext)
            }
            UpdateProduct::Desktop => format!(
                "modelprepper-{tag}-desktop-{}.{}",
                self.triple, self.archive_ext
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReleaseVersion {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

impl ReleaseVersion {
    fn parse_bare(text: &str) -> Result<Self> {
        let (core, prerelease) = match text.split_once('-') {
            Some((core, pre)) => {
                if !valid_prerelease(pre) {
                    return Err(Error::new(
                        "invalid_version",
                        "version must be a release tag such as v0.2.0",
                    ));
                }
                (core, Some(pre.to_owned()))
            }
            None => (text, None),
        };
        let mut parts = core.split('.');
        let (Some(major), Some(minor), Some(patch), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::new(
                "invalid_version",
                "version must be a release tag such as v0.2.0",
            ));
        };
        Ok(Self {
            major: parse_numeric_part(major)?,
            minor: parse_numeric_part(minor)?,
            patch: parse_numeric_part(patch)?,
            prerelease,
        })
    }

    fn parse_tag(tag: &str) -> Result<Self> {
        let bare = tag.strip_prefix('v').ok_or_else(|| {
            Error::new(
                "invalid_version",
                "version must be a release tag such as v0.2.0",
            )
        })?;
        Self::parse_bare(bare)
    }

    fn bare(&self) -> String {
        match &self.prerelease {
            Some(pre) => format!("{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => compare_prerelease(left, right),
            })
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_numeric_part(part: &str) -> Result<u64> {
    if part.is_empty()
        || !part.bytes().all(|byte| byte.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return Err(Error::new(
            "invalid_version",
            "version must be a release tag such as v0.2.0",
        ));
    }
    part.parse::<u64>()
        .map_err(|_| Error::new("invalid_version", "version number is out of range"))
}

fn valid_prerelease(pre: &str) -> bool {
    !pre.is_empty()
        && pre.split('.').all(|segment| {
            let valid_chars = !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
            let leading_zero = segment.len() > 1
                && segment.starts_with('0')
                && segment.bytes().all(|byte| byte.is_ascii_digit());
            valid_chars && !leading_zero
        })
}

fn compare_prerelease(left: &str, right: &str) -> Ordering {
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        match (left_parts.next(), right_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let ord = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
}

pub(crate) struct ReleaseHttp {
    agent: ureq::Agent,
    test_origin: Option<String>,
}

impl ReleaseHttp {
    pub(crate) fn routed(proxy: Option<&str>) -> Result<Self> {
        Ok(Self {
            agent: crate::network::agent(crate::network::route(proxy)?, 120),
            test_origin: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture(origin: &str, _version: &str) -> Self {
        Self {
            test_origin: Some(origin.to_owned()),
            agent: crate::network::agent(None, 120),
        }
    }

    fn open(&self, url: &Url, accept: Option<&str>) -> Result<ureq::http::Response<ureq::Body>> {
        let mut current = url.clone();
        let mut redirects = 0u8;
        loop {
            validate_release_url(&current, self.test_origin.as_deref())?;
            crate::network::announce(&self.agent, &current);
            let mut request = self
                .agent
                .get(current.as_str())
                .header("Accept-Encoding", "identity");
            if let Some(accept) = accept {
                request = request.header("Accept", accept);
            }
            let response = request.call().map_err(|_| {
                Error::new(
                    "release_unavailable",
                    "GitHub release request failed; network or host unreachable",
                )
            })?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirects == 5 {
                    return Err(Error::new(
                        "redirect_limit",
                        "release endpoint exceeded redirect limit",
                    ));
                }
                let mut locations = response.headers().get_all("location").iter();
                let location = match (locations.next(), locations.next()) {
                    (Some(value), None) => value.to_str().ok(),
                    _ => None,
                }
                .ok_or_else(|| {
                    Error::new("invalid_redirect", "redirect has no valid Location header")
                })?;
                current = current
                    .join(location)
                    .map_err(|_| Error::new("invalid_redirect", "invalid redirect destination"))?;
                redirects += 1;
                continue;
            }
            if response
                .headers()
                .get_all("content-encoding")
                .iter()
                .any(|value| !identity_encoding(value))
            {
                return Err(Error::new(
                    "unexpected_encoding",
                    "encoded responses cannot provide exact release bytes",
                ));
            }
            return Ok(response);
        }
    }

    pub(crate) fn get_bytes(
        &self,
        url: &Url,
        accept: Option<&str>,
        limit: u64,
    ) -> Result<(u16, Vec<u8>)> {
        let mut response = self.open(url, accept)?;
        let status = response.status().as_u16();
        if accept.is_some() && matches!(status, 403 | 429) {
            check_rate_limit(status, response.headers())?;
        }
        let bound = limit
            .checked_add(1)
            .ok_or_else(|| Error::new("invalid_limit", "byte limit is too large"))?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(bound)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::new("release_read_failed", "release response was interrupted"))?;
        if bytes.len() as u64 > limit {
            return Err(Error::new(
                "release_too_large",
                "release response exceeds the safety byte limit",
            ));
        }
        Ok((status, bytes))
    }

    fn download_to_file(
        &self,
        url: &Url,
        destination: &Path,
        limit: u64,
    ) -> Result<(String, String)> {
        let mut response = self.open(url, None)?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(Error::new(
                "release_asset_unavailable",
                format!("release asset request returned HTTP {status}"),
            ));
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
        let mut reader = response.body_mut().as_reader();
        let mut sha256 = Sha256::new();
        let mut sha512 = Sha512::new();
        let mut buf = vec![0u8; APPLICATION_READ_BYTES];
        let mut total = 0u64;
        loop {
            let read = reader.read(&mut buf).map_err(|_| {
                Error::new(
                    "release_read_failed",
                    "release archive download interrupted",
                )
            })?;
            if read == 0 {
                break;
            }
            total = total.saturating_add(read as u64);
            if total > limit {
                return Err(Error::new(
                    "archive_too_large",
                    "release archive exceeds the 128 MiB installer limit",
                ));
            }
            file.write_all(&buf[..read])
                .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
            sha256.update(&buf[..read]);
            sha512.update(&buf[..read]);
        }
        file.sync_all()
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
        Ok((hex_lower(&sha256.finalize()), hex_lower(&sha512.finalize())))
    }
}

fn identity_encoding(value: &ureq::http::HeaderValue) -> bool {
    value.to_str().is_ok_and(|text| {
        !text.is_empty()
            && text
                .split(',')
                .all(|part| part.trim().eq_ignore_ascii_case("identity"))
    })
}

fn validate_release_url(url: &Url, test_origin: Option<&str>) -> Result<()> {
    let fixture = test_origin.is_some_and(|origin| url.origin().ascii_serialization() == origin);
    let host = url.host_str().unwrap_or_default();
    let trusted_host = matches!(
        host,
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
    );
    if (!fixture && (url.scheme() != "https" || !trusted_host || url.port().is_some()))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::new(
            "untrusted_url",
            "release URL or redirect is outside the allowed GitHub HTTPS origins",
        ));
    }
    Ok(())
}

pub fn run_update(options: &UpdateOptions) -> Result<UpdateReport> {
    run_routed(options, None)
}

pub fn run_routed(options: &UpdateOptions, proxy: Option<&str>) -> Result<UpdateReport> {
    let current_version = env!("CARGO_PKG_VERSION");
    let current_exe = std::env::current_exe()
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    let target = PlatformTarget::current()?;
    let api_base = Url::parse(DEFAULT_API_BASE)
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    let download_base = Url::parse(DEFAULT_DOWNLOAD_BASE)
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    let http = ReleaseHttp {
        agent: crate::network::agent(crate::network::route(proxy)?, 120),
        test_origin: None,
    };
    let mut confirm = |prompt: &str| prompt_terminal_confirmation(prompt);
    run_update_with(
        options,
        current_version,
        &current_exe,
        target,
        &api_base,
        &download_base,
        &http,
        &mut confirm,
        &verify_extracted_binary,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_update_with(
    options: &UpdateOptions,
    current_version: &str,
    current_exe: &Path,
    target: PlatformTarget,
    api_base: &Url,
    download_base: &Url,
    http: &ReleaseHttp,
    confirm: &mut dyn FnMut(&str) -> Result<bool>,
    verify_binary: &dyn Fn(&Path, &str) -> Result<()>,
) -> Result<UpdateReport> {
    let current_ver = ReleaseVersion::parse_bare(current_version)?;
    if let Some(tag) = &options.version {
        ReleaseVersion::parse_tag(tag)?;
    }

    if is_source_checkout(current_exe) {
        return Ok(UpdateReport {
            schema_version: 1,
            status: "source_checkout",
            current_version: current_ver.bare(),
            target_version: None,
            target_tag: None,
            release_url: None,
            asset_name: None,
            sha256: None,
            sha512: None,
            update_available: false,
            updated: false,
            prerelease: false,
            network_contact: false,
            installed_path: Some(current_exe.to_path_buf()),
            guidance: Some(source_guidance(options.product).into()),
        });
    }

    let release = fetch_selected(api_base, http, options)?;
    let target_ver = ReleaseVersion::parse_tag(&release.tag_name)?;
    let is_preview = release.draft
        || release.prerelease
        || target_ver.prerelease.is_some()
        || release.tag_name == PREVIEW_ONLY_TAG;

    if release.draft {
        return Err(Error::new(
            "release_unavailable",
            "draft releases cannot be installed",
        ));
    }
    if options.version.is_none() && is_preview && !options.preview {
        return Err(Error::new(
            "prerelease_rejected",
            "latest release points to a prerelease or preview tag; pass --version <tag> explicitly to install a preview",
        ));
    }
    if let Some(requested) = &options.version
        && &release.tag_name != requested
    {
        return Err(Error::new(
            "release_mismatch",
            "GitHub release tag does not match the requested version",
        ));
    }

    let asset_name = target.named_asset(&release.tag_name, options.product);
    let already_current = if options.version.is_some() {
        target_ver == current_ver
    } else {
        target_ver <= current_ver
    };

    if already_current {
        return Ok(UpdateReport {
            schema_version: 1,
            status: "up_to_date",
            current_version: current_ver.bare(),
            target_version: Some(target_ver.bare()),
            target_tag: Some(release.tag_name),
            release_url: Some(release.html_url),
            asset_name: Some(asset_name),
            sha256: None,
            sha512: None,
            update_available: false,
            updated: false,
            prerelease: is_preview,
            network_contact: true,
            installed_path: Some(current_exe.to_path_buf()),
            guidance: None,
        });
    }

    if options.check {
        return Ok(UpdateReport {
            schema_version: 1,
            status: "update_available",
            current_version: current_ver.bare(),
            target_version: Some(target_ver.bare()),
            target_tag: Some(release.tag_name),
            release_url: Some(release.html_url),
            asset_name: Some(asset_name),
            sha256: None,
            sha512: None,
            update_available: true,
            updated: false,
            prerelease: is_preview,
            network_contact: true,
            installed_path: Some(current_exe.to_path_buf()),
            guidance: None,
        });
    }

    if !options.yes {
        let prompt = format!(
            "Update ModelPrepper {} -> {} ({}) from {}? [y/N]: ",
            current_ver.bare(),
            target_ver.bare(),
            asset_name,
            release.html_url
        );
        if !confirm(&prompt)? {
            return Ok(UpdateReport {
                schema_version: 1,
                status: "cancelled",
                current_version: current_ver.bare(),
                target_version: Some(target_ver.bare()),
                target_tag: Some(release.tag_name),
                release_url: Some(release.html_url),
                asset_name: Some(asset_name),
                sha256: None,
                sha512: None,
                update_available: true,
                updated: false,
                prerelease: is_preview,
                network_contact: true,
                installed_path: Some(current_exe.to_path_buf()),
                guidance: Some("Update cancelled; existing installation was retained.".into()),
            });
        }
    }

    validate_install_destination(current_exe)?;

    let sums_url = download_base
        .join(&format!(
            "/{REPO_SLUG}/releases/download/{}/SHA256SUMS",
            release.tag_name
        ))
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    let (sums_status, sums_bytes) = http.get_bytes(&sums_url, None, MAX_CHECKSUMS_BYTES)?;
    if sums_status != 200 {
        return Err(Error::new(
            "checksums_unavailable",
            format!("release SHA256SUMS returned HTTP {sums_status}"),
        ));
    }
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| Error::new("checksums_invalid", "SHA256SUMS must be UTF-8"))?;
    let expected_sha256 = parse_sha256sums(&sums_text, &asset_name)?;

    let sums512_url = download_base
        .join(&format!(
            "/{REPO_SLUG}/releases/download/{}/SHA512SUMS",
            release.tag_name
        ))
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    let (sums512_status, sums512_bytes) =
        http.get_bytes(&sums512_url, None, MAX_CHECKSUMS_BYTES)?;
    let expected_sha512 = match sums512_status {
        200 => {
            let text = String::from_utf8(sums512_bytes)
                .map_err(|_| Error::new("checksums_invalid", "SHA512SUMS must be UTF-8"))?;
            Some(parse_sha512sums(&text, &asset_name)?)
        }
        404 => None,
        status => {
            return Err(Error::new(
                "checksums_unavailable",
                format!("release SHA512SUMS returned HTTP {status}"),
            ));
        }
    };
    if options.product == UpdateProduct::Desktop && expected_sha512.is_none() {
        return Err(Error::new(
            "checksums_unavailable",
            "A desktop archive needs both SHA256SUMS and SHA512SUMS. The current install was not changed.",
        ));
    }

    let work = TempBuilder::new()
        .prefix("modelprepper-update-")
        .tempdir()
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    let archive_path = work.path().join(&asset_name);
    let asset_url = download_base
        .join(&format!(
            "/{REPO_SLUG}/releases/download/{}/{asset_name}",
            release.tag_name
        ))
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    let (actual_sha256, actual_sha512) =
        http.download_to_file(&asset_url, &archive_path, MAX_ARCHIVE_BYTES)?;
    if actual_sha256 != expected_sha256
        || expected_sha512
            .as_deref()
            .is_some_and(|expected| actual_sha512 != expected)
    {
        return Err(Error::new(
            "checksum_mismatch",
            "archive checksum mismatch; existing installation was retained",
        ));
    }

    if options.product == UpdateProduct::Desktop {
        let folder = options.destination.as_deref().ok_or_else(|| {
            Error::new(
                "invalid_output",
                "Choose a folder for the verified desktop archive.",
            )
        })?;
        let saved = publish_verified_archive(&archive_path, folder, &asset_name)?;
        return Ok(UpdateReport {
            schema_version: 1,
            status: "verified",
            current_version: current_ver.bare(),
            target_version: Some(target_ver.bare()),
            target_tag: Some(release.tag_name),
            release_url: Some(release.html_url),
            asset_name: Some(asset_name),
            sha256: Some(actual_sha256),
            sha512: Some(actual_sha512),
            update_available: true,
            updated: false,
            prerelease: is_preview,
            network_contact: true,
            installed_path: Some(current_exe.to_path_buf()),
            guidance: Some(format!(
                "{}\nSaved archive: {}",
                desktop_apply_guidance(target),
                saved.display()
            )),
        });
    }

    let extracted_dir = work.path().join("extracted");
    fs::create_dir(&extracted_dir)
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    extract_verified_archive(&archive_path, &extracted_dir, target)?;

    let extracted_bin = extracted_dir.join(target.binary_name);
    let extracted_license = extracted_dir.join("LICENSE");
    verify_binary(&extracted_bin, &target_ver.bare())?;

    install_verified_files(&extracted_bin, &extracted_license, current_exe)?;

    Ok(UpdateReport {
        schema_version: 1,
        status: "updated",
        current_version: current_ver.bare(),
        target_version: Some(target_ver.bare()),
        target_tag: Some(release.tag_name),
        release_url: Some(release.html_url),
        asset_name: Some(asset_name),
        sha256: Some(actual_sha256),
        sha512: Some(actual_sha512),
        update_available: true,
        updated: true,
        prerelease: is_preview,
        network_contact: true,
        installed_path: Some(current_exe.to_path_buf()),
        guidance: None,
    })
}

fn check_rate_limit(status: u16, headers: &ureq::http::HeaderMap) -> Result<()> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();
    let exhausted = number("x-ratelimit-remaining") == Some(0);
    let delay = number("retry-after");
    if status == 403 && !exhausted && delay.is_none() {
        return Ok(());
    }
    let mut message = String::from("GitHub is rate limiting release checks on this network.");
    if let Some(seconds) = delay {
        message.push_str(&format!(
            " Wait at least {seconds} seconds before retrying."
        ));
    }
    if exhausted && let Some(epoch @ 1..=253_402_300_799) = number("x-ratelimit-reset") {
        let reset = crate::hub_discovery::utc_timestamp(epoch as i64);
        message.push_str(&format!(" Retry only after {reset} (UTC)."));
    } else if delay.is_none() {
        message.push_str(" Wait at least a minute before retrying.");
    }
    Err(Error::new("release_rate_limited", message))
}

fn source_guidance(product: UpdateProduct) -> &'static str {
    match product {
        UpdateProduct::Cli => {
            "This binary is running from a source checkout or Cargo build directory. Update with: git pull && cargo build --locked --release"
        }
        UpdateProduct::Desktop => {
            "This desktop build is running from a source checkout. Update with: git pull && cargo build --manifest-path desktop/Cargo.toml --locked --release"
        }
    }
}

fn desktop_apply_guidance(target: PlatformTarget) -> &'static str {
    if target.triple.contains("windows") {
        "Checksums matched. Close ModelPrepper before replacing it. Windows cannot replace the running program. Extract the verified zip to a new folder and start modelprepper-desktop.exe there. Back up the catalog first. The current install was not changed."
    } else if target.triple.contains("apple") {
        "Checksums matched. Close ModelPrepper, extract the verified archive, and open the new ModelPrepper.app. Back up the catalog first. The current install was not changed."
    } else {
        "Checksums matched. Close ModelPrepper, extract the verified archive to a new folder, and start modelprepper-desktop. Back up the catalog first. The current install was not changed."
    }
}

fn publish_verified_archive(
    archive: &Path,
    destination_dir: &Path,
    asset_name: &str,
) -> Result<PathBuf> {
    let text = destination_dir
        .to_str()
        .ok_or_else(|| Error::new("invalid_output", "Choose a folder with its full path."))?;
    if !destination_dir.is_absolute()
        || text.chars().any(char::is_control)
        || text
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
    {
        return Err(Error::new(
            "invalid_output",
            "Choose a folder with its full path.",
        ));
    }
    if asset_name.is_empty() || asset_name.contains(['/', '\\']) || asset_name.contains("..") {
        return Err(Error::new(
            "release_invalid",
            "release asset name is not a single file",
        ));
    }
    for ancestor in destination_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if crate::vault::is_link_or_reparse(&meta) => {
                return Err(Error::new(
                    "symlink_rejected",
                    "destination folder cannot be or have symlink or reparse-point ancestors",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::new("update_io_failed", error.to_string())),
        }
    }
    let meta = fs::symlink_metadata(destination_dir).map_err(|_| {
        Error::new(
            "invalid_output",
            "The destination folder is not available. Choose another folder.",
        )
    })?;
    if !meta.is_dir() {
        return Err(Error::new(
            "invalid_output",
            "The destination is not a folder.",
        ));
    }
    let output = destination_dir.join(asset_name);
    let existing_err = || {
        Error::new(
            "update_destination_exists",
            "That folder already has this archive. Choose a different folder. Nothing was replaced.",
        )
    };
    match fs::symlink_metadata(&output) {
        Ok(meta) if crate::vault::is_link_or_reparse(&meta) => {
            return Err(Error::new(
                "symlink_rejected",
                "destination archive path cannot be a symlink or reparse point",
            ));
        }
        Ok(_) => return Err(existing_err()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new("update_io_failed", error.to_string())),
    }
    let mut temp = TempBuilder::new()
        .prefix(&format!(".{asset_name}.partial-"))
        .tempfile_in(destination_dir)
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    {
        let mut input = File::open(archive)
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
        io::copy(&mut input, temp.as_file_mut())
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
        temp.as_file()
            .sync_all()
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    }
    match temp.persist_noclobber(&output) {
        Ok(_) => Ok(output),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            if let Ok(meta) = fs::symlink_metadata(&output)
                && crate::vault::is_link_or_reparse(&meta)
            {
                return Err(Error::new(
                    "symlink_rejected",
                    "destination archive path cannot be a symlink or reparse point",
                ));
            }
            Err(existing_err())
        }
        Err(error) => Err(Error::new("update_io_failed", error.error.to_string())),
    }
}

fn fetch_selected(
    api_base: &Url,
    http: &ReleaseHttp,
    options: &UpdateOptions,
) -> Result<GitHubRelease> {
    if options.preview && options.version.is_none() {
        return fetch_newest_preview(api_base, http);
    }
    let release = fetch_release(api_base, http, options.version.as_deref())?;
    if options.preview && !release.prerelease {
        return Err(Error::new(
            "channel_mismatch",
            "the requested tag is not a preview release; use the stable channel for a stable tag",
        ));
    }
    Ok(release)
}

fn fetch_newest_preview(api_base: &Url, http: &ReleaseHttp) -> Result<GitHubRelease> {
    let mut url = api_base
        .join(&format!("/repos/{REPO_SLUG}/releases"))
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    url.query_pairs_mut().append_pair("per_page", "20");
    let (status, bytes) = http.get_bytes(
        &url,
        Some("application/vnd.github+json"),
        MAX_RELEASE_JSON_BYTES,
    )?;
    if status != 200 {
        return Err(Error::new(
            "release_unavailable",
            format!(
                "GitHub releases API returned HTTP {status}. Check GitHub availability and your network route before retrying."
            ),
        ));
    }
    let releases: Vec<GitHubRelease> = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("release_invalid", "GitHub release list could not be parsed"))?;
    let mut best: Option<(ReleaseVersion, GitHubRelease)> = None;
    for release in releases {
        if release.draft || !release.prerelease {
            continue;
        }
        let Ok(version) = ReleaseVersion::parse_tag(&release.tag_name) else {
            continue;
        };
        if best.as_ref().is_none_or(|(current, _)| version > *current) {
            best = Some((version, release));
        }
    }
    let (_, release) = best.ok_or_else(|| {
        Error::new(
            "no_preview_release",
            "no preview release is published in the newest 20 releases; the stable channel stays separate",
        )
    })?;
    accept_release(release)
}

fn fetch_release(
    api_base: &Url,
    http: &ReleaseHttp,
    requested_tag: Option<&str>,
) -> Result<GitHubRelease> {
    let path = match requested_tag {
        Some(tag) => format!("/repos/{REPO_SLUG}/releases/tags/{tag}"),
        None => format!("/repos/{REPO_SLUG}/releases/latest"),
    };
    let url = api_base
        .join(&path)
        .map_err(|error| Error::new("untrusted_url", error.to_string()))?;
    let (status, bytes) = http.get_bytes(
        &url,
        Some("application/vnd.github+json"),
        MAX_RELEASE_JSON_BYTES,
    )?;
    if status == 404 {
        return match requested_tag {
            Some(tag) => Err(Error::new(
                "release_not_found",
                format!("release tag {tag} was not found on GitHub"),
            )),
            None => Err(Error::new(
                "no_stable_release",
                "no stable GitHub release is published yet; build from source or pass --version <tag> for an explicit published tag",
            )),
        };
    }
    if status != 200 {
        return Err(Error::new(
            "release_unavailable",
            format!(
                "GitHub releases API returned HTTP {status}. Check GitHub availability and your network route before retrying."
            ),
        ));
    }
    let release: GitHubRelease = serde_json::from_slice(&bytes).map_err(|_| {
        Error::new(
            "release_invalid",
            "GitHub release metadata could not be parsed",
        )
    })?;
    accept_release(release)
}

fn accept_release(mut release: GitHubRelease) -> Result<GitHubRelease> {
    if release
        .html_url
        .bytes()
        .any(|byte| byte < 0x20 || byte == 0x7f)
    {
        return Err(Error::new(
            "release_invalid",
            "release notes URL contains control characters",
        ));
    }
    let parsed_url = Url::parse(&release.html_url)
        .map_err(|_| Error::new("release_invalid", "release notes URL is invalid"))?;
    let expected_prefix = format!("/{REPO_SLUG}/releases/");
    if parsed_url.scheme() != "https"
        || parsed_url.host_str() != Some("github.com")
        || parsed_url.port().is_some()
        || !parsed_url.username().is_empty()
        || parsed_url.password().is_some()
        || !parsed_url.path().starts_with(&expected_prefix)
    {
        return Err(Error::new(
            "release_invalid",
            "release notes URL must point to https://github.com/blisspixel/ModelPrepper/releases/",
        ));
    }
    release.html_url = parsed_url.to_string();
    Ok(release)
}

pub(crate) fn is_source_checkout(exe_path: &Path) -> bool {
    let Some(exe_dir) = exe_path.parent() else {
        return false;
    };
    let dir_name = exe_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let in_cargo_profile_dir = matches!(dir_name, "debug" | "release" | "deps");
    for ancestor in exe_dir.ancestors().take(4) {
        if ancestor.join("Cargo.toml").is_file() && ancestor.join("src").join("main.rs").is_file() {
            return true;
        }
        if in_cargo_profile_dir
            && (ancestor.join(".cargo-lock").is_file() || ancestor.join("CACHEDIR.TAG").is_file())
        {
            return true;
        }
    }
    false
}

pub(crate) fn parse_sha256sums(text: &str, asset: &str) -> Result<String> {
    parse_checksums(text, asset, 64)
}

pub(crate) fn parse_sha512sums(text: &str, asset: &str) -> Result<String> {
    parse_checksums(text, asset, 128)
}

fn parse_checksums(text: &str, asset: &str, expected_hex_len: usize) -> Result<String> {
    let mut found: Option<String> = None;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let Some((digest, name)) = line.split_once("  ") else {
            continue;
        };
        if name != asset {
            continue;
        }
        if digest.len() != expected_hex_len
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Error::new(
                "checksums_invalid",
                "release checksum entry is invalid",
            ));
        }
        if found.replace(digest.to_owned()).is_some() {
            return Err(Error::new(
                "checksums_invalid",
                "release checksum entry is duplicated",
            ));
        }
    }
    found.ok_or_else(|| {
        Error::new(
            "checksums_invalid",
            format!("release checksum entry for {asset} is missing"),
        )
    })
}

fn parse_confirmation(answer: &str) -> bool {
    let trimmed = answer.trim();
    trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes")
}

fn prompt_terminal_confirmation(prompt: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        return Err(Error::new(
            "confirmation_required",
            "update requires confirmation; rerun in a terminal or pass --yes",
        ));
    }
    let mut stderr = io::stderr().lock();
    write!(stderr, "{prompt}")
        .and_then(|()| stderr.flush())
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    Ok(parse_confirmation(&answer))
}

fn extract_verified_archive(
    archive: &Path,
    output_dir: &Path,
    target: PlatformTarget,
) -> Result<()> {
    #[cfg(windows)]
    {
        extract_zip(archive, output_dir, target.binary_name)
    }
    #[cfg(not(windows))]
    {
        extract_tar_gz(archive, output_dir, target.binary_name)
    }
}

#[cfg(windows)]
fn extract_zip(archive: &Path, output_dir: &Path, binary_name: &str) -> Result<()> {
    let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Path]::GetFullPath($env:MP_ARCHIVE)
$out = [IO.Path]::GetFullPath($env:MP_OUT)
$bin = $env:MP_BIN
$limit = [int64]134217728
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $expected = (@('LICENSE', $bin) | Sort-Object) -join ','
    $names = @($zip.Entries | ForEach-Object { $_.FullName } | Sort-Object)
    if ($zip.Entries.Count -ne 2 -or ($names -join ',') -cne $expected) {
        throw "Archive must contain exactly $bin and LICENSE."
    }
    $buffer = New-Object byte[] 65536
    foreach ($entry in $zip.Entries) {
        $kind = ($entry.ExternalAttributes -shr 16) -band 0xF000
        if ($kind -ne 0 -and $kind -ne 0x8000) {
            throw 'Archive entries must be regular files.'
        }
        if ($entry.Length -gt $limit) {
            throw 'Archive entry exceeds the 128 MiB installer limit.'
        }
        $dest = Join-Path $out $entry.FullName
        $inStream = $entry.Open()
        $outStream = [IO.File]::Open($dest, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $written = [int64]0
        try {
            while (($read = $inStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                $written += $read
                if ($written -gt $limit) {
                    throw 'Archive entry exceeds the 128 MiB installer limit.'
                }
                $outStream.Write($buffer, 0, $read)
            }
            $outStream.Flush($true)
        } catch {
            $outStream.Dispose()
            $outStream = $null
            if (Test-Path -LiteralPath $dest) { Remove-Item -LiteralPath $dest -Force }
            throw
        } finally {
            if ($outStream) { $outStream.Dispose() }
            $inStream.Dispose()
        }
    }
} finally {
    $zip.Dispose()
}
"#;
    let powershell = std::env::var_os("SystemRoot")
        .map(|root| {
            PathBuf::from(root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("powershell"));
    let output = Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .env("MP_ARCHIVE", archive)
        .env("MP_OUT", output_dir)
        .env("MP_BIN", binary_name)
        .output()
        .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(Error::new(
            "archive_invalid",
            format!(
                "archive verification failed: {}",
                detail.lines().next().unwrap_or("invalid zip archive")
            ),
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn resolve_tool(candidates: &[&str], fallback: &str) -> PathBuf {
    candidates
        .iter()
        .find(|path| Path::new(path).is_file())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(fallback))
}

#[cfg(not(windows))]
fn run_tar_listing(tar: &Path, archive: &Path, flag: &str, err_msg: &str) -> Result<String> {
    const LISTING_LIMIT: usize = 64 * 1024;
    let mut child = Command::new(tar)
        .arg(flag)
        .arg(archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::new("archive_invalid", "archive listing pipe unavailable"))?;
    let mut buf = Vec::new();
    stdout
        .take((LISTING_LIMIT + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
    if buf.len() > LISTING_LIMIT {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new(
            "archive_invalid",
            "archive listing exceeds size limit",
        ));
    }
    let status = child
        .wait()
        .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
    if !status.success() {
        return Err(Error::new("archive_invalid", err_msg));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(not(windows))]
fn extract_tar_gz(archive: &Path, output_dir: &Path, binary_name: &str) -> Result<()> {
    let tar = resolve_tool(&["/usr/bin/tar", "/bin/tar"], "tar");
    let listed_text = run_tar_listing(&tar, archive, "-tzf", "archive listing failed")?;
    let mut names: Vec<String> = listed_text.lines().map(str::to_owned).collect();
    names.sort();
    let mut expected = vec!["LICENSE".to_owned(), binary_name.to_owned()];
    expected.sort();
    if names != expected {
        return Err(Error::new(
            "archive_invalid",
            format!("archive must contain exactly {binary_name} and LICENSE"),
        ));
    }

    let details_text = run_tar_listing(&tar, archive, "-tvzf", "archive inspection failed")?;
    let detail_lines: Vec<&str> = details_text
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.is_empty())
        .collect();
    if detail_lines.len() != 2 || !detail_lines.iter().all(|line| line.starts_with('-')) {
        return Err(Error::new(
            "archive_invalid",
            "archive entries must be regular files",
        ));
    }

    for entry in ["LICENSE", binary_name] {
        let mut child = Command::new(&tar)
            .arg("-xOzf")
            .arg(archive)
            .arg(entry)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::new("archive_invalid", "archive extraction pipe unavailable"))?;
        let out_path = output_dir.join(entry);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out_path)
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
        let mut buf = vec![0u8; APPLICATION_READ_BYTES];
        let mut written = 0u64;
        loop {
            let read = stdout
                .read(&mut buf)
                .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
            if read == 0 {
                break;
            }
            written = written.saturating_add(read as u64);
            if written > MAX_ARCHIVE_BYTES {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::new(
                    "archive_too_large",
                    "archive entry exceeds the 128 MiB installer limit",
                ));
            }
            file.write_all(&buf[..read])
                .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
        }
        let status = child
            .wait()
            .map_err(|error| Error::new("archive_invalid", error.to_string()))?;
        if !status.success() {
            return Err(Error::new("archive_invalid", "archive extraction failed"));
        }
        file.sync_all()
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    }
    set_executable_mode(&output_dir.join(binary_name))?;
    Ok(())
}

fn verify_extracted_binary(binary: &Path, expected_version: &str) -> Result<()> {
    let output = Command::new(binary)
        .arg("--version")
        .output()
        .map_err(|error| Error::new("version_mismatch", error.to_string()))?;
    let observed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let expected = format!("modelprepper {expected_version}");
    if !output.status.success() || observed != expected {
        return Err(Error::new(
            "version_mismatch",
            "extracted binary version does not match release tag; existing installation was retained",
        ));
    }
    Ok(())
}

fn validate_install_destination(destination: &Path) -> Result<()> {
    let install_dir = destination.parent().ok_or_else(|| {
        Error::new(
            "update_io_failed",
            "executable path has no parent directory",
        )
    })?;
    for ancestor in install_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if crate::vault::is_link_or_reparse(&meta) => {
                return Err(Error::new(
                    "symlink_rejected",
                    "install directory cannot have symlink or reparse-point ancestors",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::new("update_io_failed", error.to_string())),
        }
    }
    let license = install_dir.join("modelprepper.LICENSE");
    if destination
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("modelprepper.LICENSE"))
    {
        return Err(Error::new(
            "update_io_failed",
            "executable and license must have distinct paths",
        ));
    }
    for path in [destination, &license] {
        match fs::symlink_metadata(path) {
            Ok(meta) if crate::vault::is_link_or_reparse(&meta) => {
                return Err(Error::new(
                    "symlink_rejected",
                    "existing executable or license cannot be a symlink or reparse point",
                ));
            }
            Ok(meta) if !meta.is_file() => {
                return Err(Error::new(
                    "update_io_failed",
                    "existing executable and license must be regular files",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::new("update_io_failed", error.to_string())),
        }
    }
    Ok(())
}

fn install_verified_files(
    extracted_bin: &Path,
    extracted_license: &Path,
    destination: &Path,
) -> Result<()> {
    validate_install_destination(destination)?;
    let install_dir = destination.parent().ok_or_else(|| {
        Error::new(
            "update_io_failed",
            "executable path has no parent directory",
        )
    })?;
    let license_tmp = install_dir.join(format!(".modelprepper-license-{}", Uuid::new_v4()));
    if let Err(error) = copy_synced(extracted_license, &license_tmp) {
        let _ = fs::remove_file(&license_tmp);
        return Err(error);
    }

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let candidate = install_dir.join(format!(".modelprepper-update-{}{suffix}", Uuid::new_v4()));
    if let Err(error) =
        copy_synced(extracted_bin, &candidate).and_then(|()| set_executable_mode(&candidate))
    {
        let _ = fs::remove_file(&candidate);
        let _ = fs::remove_file(&license_tmp);
        return Err(error);
    }

    let license_dest = install_dir.join("modelprepper.LICENSE");
    // Publish the executable last so a license error leaves it untouched.
    let publication = publish_with_rollback(&license_tmp, &license_dest, || {
        #[cfg(windows)]
        {
            // The running executable must be moved aside before replacement.
            publish_with_rollback(&candidate, destination, || Ok(()))
        }
        #[cfg(not(windows))]
        fs::rename(&candidate, destination)
    });
    if let Err(error) = publication {
        let _ = fs::remove_file(&candidate);
        let _ = fs::remove_file(&license_tmp);
        return Err(Error::new("update_io_failed", error.to_string()));
    }
    #[cfg(windows)]
    cleanup_stale_backups(install_dir, destination);
    #[cfg(unix)]
    if let Ok(dir) = File::open(install_dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn publish_with_rollback(
    staged: &Path,
    destination: &Path,
    finish: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    // A failed restore must survive subsequent runs of cleanup_stale_backups.
    let backup = destination.with_file_name(format!(".modelprepper-recovery-{}", Uuid::new_v4()));
    let previous = match fs::rename(destination, &backup) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let published = fs::rename(staged, destination);
    let installed = published.is_ok();
    if let Err(error) = published.and_then(|()| finish()) {
        if previous {
            fs::rename(&backup, destination).map_err(|restore| {
                io::Error::other(format!(
                    "{error}. Could not restore {} ({restore}). Recover the previous file from {}",
                    destination.display(),
                    backup.display()
                ))
            })?;
        } else if installed {
            fs::remove_file(destination).map_err(|remove| {
                io::Error::other(format!(
                    "{error}. Could not remove the new file {} ({remove})",
                    destination.display()
                ))
            })?;
        }
        return Err(error);
    }
    if previous {
        let removed = fs::remove_file(&backup);
        // Windows can keep the running image locked until the process exits.
        #[cfg(windows)]
        if removed.is_err()
            && destination
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            let stale =
                destination.with_file_name(format!(".modelprepper-old-{}.exe", Uuid::new_v4()));
            let _ = fs::rename(backup, stale);
        }
        #[cfg(not(windows))]
        let _ = removed;
    }
    Ok(())
}

fn copy_synced(source: &Path, destination: &Path) -> Result<()> {
    let mut input =
        File::open(source).map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    io::copy(&mut input, &mut output)
        .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    output
        .sync_all()
        .map_err(|error| Error::new("update_io_failed", error.to_string()))
}

#[cfg(any(windows, test))]
fn cleanup_stale_backups(install_dir: &Path, destination: &Path) {
    let Ok(entries) = fs::read_dir(install_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if destination
            .file_name()
            .is_some_and(|file| file.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let Some(id) = name
            .strip_prefix(".modelprepper-old-")
            .and_then(|part| part.strip_suffix(".exe"))
        else {
            continue;
        };
        if let Ok(uuid) = Uuid::parse_str(id)
            && uuid.get_version_num() == 4
            && uuid.get_variant() == uuid::Variant::RFC4122
            && uuid.to_string() == id
            && entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn set_executable_mode(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(|error| Error::new("update_io_failed", error.to_string()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests;
