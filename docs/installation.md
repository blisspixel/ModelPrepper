# Native installation

Installer scripts are implemented for release binaries and have offline fixture tests. Production binaries are not qualified. Current builds are `v0.x` previews, published as GitHub prereleases for Windows, Linux and macOS; see [preview releases](release.md#preview-releases). The default `latest` lookup selects a stable GitHub release and ignores prereleases, so until Version 1 it finds nothing; name a preview version as shown below. Tag `v0.1.0` is a historical Windows x64 preview and is never selected. You can also build from source; see [getting started](getting-started.md).

## Before upgrading

If you already have a vault, stop scheduled jobs and use your existing version to make a private snapshot outside your vault. Supply the same `--config` you normally use.

```text
modelprepper catalog-backup --output catalog-before-upgrade.sqlite3
```

Keep the returned checksum, original config and previous binary. [Restore instructions](headless-linux.md#recover-before-depending-on-the-archive) explain how to open the snapshot in a fresh private directory. Model files need their own backups. Versions v0.5.0 through v0.16.0 use schema 9. Versions v0.17.0 through v0.22.0 use schema 11. Version 0.23.0 and later upgrade earlier catalogs in place to schema 12. Binaries before 0.23.0 cannot open the upgraded catalog.

## Install a preview

For the native window, use the [desktop archives](desktop.md#download). The commands below install or update only the CLI.

Install a CLI preview by naming the version. Replace `v0.28.0` with the preview you want from the [releases page](https://github.com/blisspixel/ModelPrepper/releases).

Windows PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/blisspixel/ModelPrepper/main/install.ps1))) -Version v0.28.0
```

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/blisspixel/ModelPrepper/main/install.sh | sh -s -- --version v0.28.0
```

The installer verifies the archive against the release `SHA256SUMS` (and `SHA512SUMS` when published on online installs, or via optional `--sha512` / `-Sha512` for offline archives) and checks the executable version before installing. Later, `modelprepper update --version <tag>` moves to another preview.

## One-command release installation

After the first qualified release, Windows PowerShell will use:

```powershell
irm https://raw.githubusercontent.com/blisspixel/ModelPrepper/main/install.ps1 | iex
```

Linux and macOS will use:

```sh
curl -fsSL https://raw.githubusercontent.com/blisspixel/ModelPrepper/main/install.sh | sh
```

These follow the native bootstrap pattern used by [Codex CLI](https://github.com/openai/codex) and [Claude Code](https://code.claude.com/docs/en/setup). ModelPrepper selects a platform binary, resolves a stable release, verifies its archive SHA-256 against `SHA256SUMS` (`cargo xtask package` also publishes `SHA512SUMS`, and `modelprepper update` verifies both), validates archive contents, checks the executable version, and replaces an installation only after those checks succeed. No Rust, Python, Node, model server, or GPU is needed to install or run it.

The bootstrap and checksums come from project-controlled GitHub hosting. Checksums detect mismatched bytes. Review and retain the installer at a trusted revision and obtain trusted checksums separately.

## Verify release provenance before extraction

Use a trusted [GitHub CLI](https://cli.github.com/manual/gh_attestation_verify) on your PATH with access to public attestations. Set the tag and the independently reviewed 40-character lowercase source commit for that release. Use the installer from a revision that supports this option.

```sh
sh install.sh --version "${TAG:?set TAG}" --verify-online-source "${COMMIT:?set COMMIT}"
```

```powershell
.\install.ps1 -Version $Tag -VerifyOnlineSource $Commit
```

This option contacts GitHub even for a local archive. After hashing the staged archive, the installer requires signed build provenance for those bytes from the ModelPrepper release workflow on GitHub-hosted runners, the exact tag ref and the supplied source commit. A missing verifier, unsupported flags, unavailable attestation or mismatch stops installation before extraction. A build dispatched from a branch may lack the required tag evidence.

Omit this option for disconnected use and supply the usual trusted offline checksums. The option applies to this installation only. The built-in updater has its own checksum policy. A matching attestation identifies the build source and workflow. Review that source and the bootstrap script separately.

## Paths and platform boundaries

| Platform | Default executable | Installer archive target |
| --- | --- | --- |
| Windows x64 | %LOCALAPPDATA%\ModelPrepper\bin\modelprepper.exe | x86_64-pc-windows-msvc |
| Linux x64 / ARM64 | ~/.local/bin/modelprepper | x86_64 / aarch64-unknown-linux-gnu |
| macOS on Apple silicon (M1 or newer) | ~/.local/bin/modelprepper | aarch64-apple-darwin |

The macOS installer selects the native ARM64 archive even when the terminal runs under Rosetta. The historical v0.2.0 preview also included an Intel Mac archive. Future builds target Apple silicon only.

This table identifies archive formats, not qualified clean-machine production releases. Linux CLI and desktop archives target `glibc 2.39+` (built on Ubuntu 24.04 LTS for x64 and ARM64 and gated by `max-glibc 2.39`, compatible with Debian 13, Ubuntu 24.04 LTS, Ubuntu 26.04 LTS, and newer hosts); broader distro and clean-machine tests remain open. Musl, Windows ARM64, and arbitrary NAS appliances are not implied support. Unsupported architectures fail with an explanation.

Windows updates current-process and user PATH unless -NoPath is supplied. Open a new terminal for other processes to see the change. Linux/macOS print an instruction if the directory is outside PATH and do not edit shell startup files. Installers do not request administrator privileges, create a vault, download a model, schedule jobs, or change collections.

## Pin a version or directory

Download and review the script before passing options. These examples target a published preview tag (`v0.28.0`) with reviewed local scripts:

```powershell
.\install.ps1 -Version v0.28.0 -InstallDir C:\Tools\ModelPrepper -NoPath
```

```sh
sh install.sh --version v0.28.0 --install-dir "$HOME/tools/modelprepper"
```

Prerelease tags can be selected explicitly. The default latest endpoint selects stable releases. There is no source-build fallback or background upgrade. Rerun with a chosen version to upgrade or downgrade. Model data remains separate from the executable.

## Installer staging and rollback

The current `install.sh` and `install.ps1` scripts verify a temporary copy of the archive, inspect its entries and run the extracted binary with `--version`. A checksum failure, failed version check or tag mismatch stops installation before either installed file changes.

The scripts stage both files in the destination directory, retain any previous license, publish `modelprepper.LICENSE` and replace the executable last. If executable replacement fails, they try to restore the previous license or remove the new license if none existed. The Unix installer briefly ignores HUP, INT and TERM during publication and rollback. On Windows, the installer attempts to restore a missing executable from its backup even if license recovery fails. Close any program holding the executable open before retrying.

These are separate filesystem operations. A power loss, interrupted process, concurrent installer or failed rollback can leave a mixed installation. Windows PATH changes occur after file replacement. If installation reports an error, run the executable by its full path with `--version` and check the adjacent license against the trusted archive. Preserve any remaining `.modelprepper-*` backups until you have verified both files. To restore the earlier version, use its reviewed installer and trusted archive. Check [catalog compatibility](#before-upgrading) before opening an upgraded vault.

## User-run CLI updates

Installed native binaries provide an explicit `update` command that contacts GitHub Releases only when you run it. No background check, telemetry, or log file is created:

```text
modelprepper update --check
modelprepper update
modelprepper update --version v0.28.0 --yes
```

`update --check` reports the current version, the latest stable release version, and the release notes URL without downloading an archive. `update` prompts for confirmation (or requires `--yes` when non-interactive), downloads `SHA256SUMS` (and `SHA512SUMS` when published) plus the platform archive, verifies the exact SHA-256 and SHA-512 digests, checks archive entries and `--version`, and replaces the executable only after all checks pass. Cancellation and verification failures leave the current binary untouched.

Source builds after v0.28.0 also reject nonregular update destinations. The CLI stages both files and publishes the executable last. If replacement fails, it tries to restore the old license or remove the newly added license. On Windows it also attempts to restore a displaced executable. If restoration fails, keep the reported `.modelprepper-recovery-*` file and recover the previous file from it before retrying. After a successful Windows update, cleanup only targets old executable names with the generated version 4 UUID format and skips the current executable. This is ordinary error recovery. A crash or loss of power can still interrupt publication.

The built-in updater checks release checksums. It does not authenticate the build workflow. For that additional check, use the [explicit installer provenance option](#verify-release-provenance-before-extraction) with an independently reviewed source commit.

The desktop window does not run this command. [Check for a desktop update](desktop.md#check-for-a-desktop-update) saves a verified archive and leaves the running program in place.

If GitHub limits release checks on your network, `release_rate_limited` reports a wait interval or UTC reset time when available. Wait until both limits have passed before retrying. An ordinary denial or outage remains `release_unavailable`.

The default channel reads `/releases/latest` and refuses drafts, prereleases, and the historical `v0.1.0` Windows preview tag. Pass `--version <tag>` to target a specific published tag explicitly. When run from a source checkout or Cargo build directory, `update` stays offline and prints `cargo build --locked --release` rebuild guidance.

Linked installation ancestors or executable destinations are rejected. Checksum or version failure retains the existing binary. Windows replacement may fail if the executable is in use; stop it and retry. Concurrent installations into one directory are not qualified.

## Offline installation

Keep the reviewed installer, platform archive, trusted `SHA256SUMS` (and `SHA512SUMS` for independent archival verification), license, dependency notices, and provenance on independent media. Pass the archive's exact trusted SHA-256 digest:

```powershell
.\install.ps1 -Version v0.28.0 -ArchivePath .\modelprepper-v0.28.0-x86_64-pc-windows-msvc.zip -Sha256 YOUR_DIGEST -NoPath
```

```sh
sh install.sh --version v0.28.0 --archive ./modelprepper-v0.28.0-x86_64-unknown-linux-gnu.tar.gz --sha256 YOUR_DIGEST
```

Replace YOUR_DIGEST with 64 lowercase hexadecimal characters. With the online provenance option omitted, local archive installation makes no network requests and still checks archive contents and executable version. A trusted local binary can also be copied and run directly.

## Packaging and verification

`cargo xtask package` verifies a native binary's version, creates a zip/tar.gz containing exactly the executable and MIT LICENSE with fixed metadata, and records both SHA256SUMS and SHA512SUMS. Installers retain modelprepper.LICENSE alongside the executable. Existing assets cannot be overwritten. Deterministic packaging does not claim reproducible compiler output.

```text
cargo build --locked --release
cargo xtask package --binary target/release/modelprepper.exe --version v0.28.0 --output-dir target/release-assets
cargo xtask test-installers --binary target/release/modelprepper.exe
```

Use `target/release/modelprepper` on Linux and macOS. The native CI jobs run the offline installer fixtures after building the CLI. One fixture supplies both correct archive digests but requests a different version. Another blocks executable replacement with a file lock on Windows or a simulated rename failure on Linux and macOS. On Unix it also sends TERM after the license changes. It checks rollback with and without a previous license, preservation of the executable and config, temporary file cleanup and a successful retry.

These tests run in temporary directories. Clean-machine setup, architecture smoke tests, dependency notices, provenance and the other [release gates](release.md) still require separate evidence.
