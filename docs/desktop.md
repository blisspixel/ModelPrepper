# Native desktop app

ModelPrepper Desktop opens a native Rust window on Linux, Apple silicon macOS and Windows. The desktop and CLI use the same configuration and catalog. Desktop uses [eframe](https://docs.rs/eframe/0.38.1/eframe/) with a native window and AccessKit. Windows uses wgpu with Direct3D support. Linux and macOS use OpenGL. It links the same vault library as the CLI. The separate Cargo workspace keeps the windowing dependencies out of headless installations.

Read [first steps](start.md) in your language. Open `START-HERE.txt` next to the executable on Linux or Windows. On macOS, choose **Show Package Contents** on ModelPrepper.app and open **Contents / Resources / START-HERE.txt**. These draft translations preserve the English button names.

## Download

Choose a desktop archive from [v0.28.0](https://github.com/blisspixel/ModelPrepper/releases/tag/v0.28.0). The CLI installers install only the command-line program.

**Linux accessibility update.** The v0.28.0 Linux desktop archives use a D-Bus dependency affected by [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html). An unexpected message header can disconnect the application from the bus. [Build from the updated checkout](#run-from-a-checkout) for the fix. The headless CLI does not use this adapter.

| Computer | Desktop archive | Open after extraction |
| --- | --- | --- |
| Apple silicon Mac | [macOS ARM64](https://github.com/blisspixel/ModelPrepper/releases/download/v0.28.0/modelprepper-v0.28.0-desktop-aarch64-apple-darwin.tar.gz) | `ModelPrepper.app` |
| Windows x64 | [Windows ZIP](https://github.com/blisspixel/ModelPrepper/releases/download/v0.28.0/modelprepper-v0.28.0-desktop-x86_64-pc-windows-msvc.zip) | `modelprepper-desktop.exe` |
| Linux x64 | [Linux x64](https://github.com/blisspixel/ModelPrepper/releases/download/v0.28.0/modelprepper-v0.28.0-desktop-x86_64-unknown-linux-gnu.tar.gz) | `./modelprepper-desktop` |
| Linux ARM64 | [Linux ARM64](https://github.com/blisspixel/ModelPrepper/releases/download/v0.28.0/modelprepper-v0.28.0-desktop-aarch64-unknown-linux-gnu.tar.gz) | `./modelprepper-desktop` |

These portable archives have GitHub build attestations and checksums. They have no Apple Developer ID, notarization or Windows publisher signature. Your OS may refuse to open them. Keep system protections enabled and [build from source](#run-from-a-checkout) if needed. Linux archives target `glibc 2.39+` (built on Ubuntu 24.04 LTS for x64 and ARM64 and checked against a `max-glibc 2.39` ELF symbol ceiling for Debian 13, Ubuntu 24.04 LTS, Ubuntu 26.04 LTS, and newer hosts) and require a graphical session with OpenGL. On Ubuntu with X11, install `libxkbcommon-x11-0`.

1. Compare the downloaded file with its exact entry in the release's `SHA256SUMS`. For example, use `sha256sum` on Linux, `shasum -a 256` on macOS or `Get-FileHash` in PowerShell. Stop on any mismatch.
2. To check build provenance with GitHub CLI, run `gh attestation verify FILE -R blisspixel/ModelPrepper --source-ref refs/tags/v0.28.0 --signer-workflow blisspixel/ModelPrepper/.github/workflows/release.yml` with the archive filename in place of `FILE`.
3. Extract to a new folder outside the vault. Keep the accompanying licenses and notices. [Back up the catalog](installation.md#before-upgrading) before opening an existing vault.
4. To upgrade, close the app and extract the replacement separately. Removing the app folder leaves your config, catalog and models in their own locations.

## Run from a checkout

Install the [Rust toolchain](../rust-toolchain.toml) through rustup. On Linux use a graphical X11 or Wayland session with OpenGL, xkbcommon (including `libxkbcommon-x11-0` for X11 on Ubuntu) and the development packages listed in the [desktop CI job](../.github/workflows/ci.yml). From the repository root run

```text
cargo run --locked --manifest-path desktop/Cargo.toml
```

The desktop config field uses the [CLI defaults](getting-started.md#configure-and-adopt-storage), including `MODELPREPPER_CONFIG`. Use an absolute path. Opening the window does not open a catalog, contact a publisher, enable a timer or check for updates.

Linux source builds keep AccessKit enabled and use [nexaccess-unix](https://crates.io/crates/nexaccess-unix) for the AT-SPI bridge with `zbus` 6.9.0. A [local compatibility crate](../desktop/accesskit-unix/Cargo.toml) forwards the adapter API and runtime selection used by the windowing library. Windows and macOS keep their native adapters. See the [accessibility checks](quality.md#linux-desktop-accessibility).

## Appearance

Choose **System**, **Light** or **Dark** at the bottom of the sidebar or in the top menu on a narrow window. System follows the theme reported by the desktop and uses light when unavailable. An explicit selection saves just the display preference in `desktop-appearance` in the standard per-user ModelPrepper configuration directory. It stays separate from the vault, including when using a custom configuration.

## Screenshots

These Linux examples use small local files. Choose an image for a larger view.

| Create a vault | Keep tools offline | Verify files |
| --- | --- | --- |
| [![Choose storage](assets/desktop-setup.png)](assets/desktop-setup.png) | [![Review a local tool folder](assets/desktop-tools.png)](assets/desktop-tools.png) | [![Check saved files](assets/desktop-verify.png)](assets/desktop-verify.png) |

## Find and protect a model

- In **Add model**, choose a dated starter to fill in the form. Offline fit estimates use local hardware information. Test the actual model with your runtime before relying on it.
- **Search Hugging Face** sends your keyword or tag to the publisher for one page of up to 20 candidates. **Open snapshot offline** reads a local schema 1 result instead. A missing entry proves nothing about availability. Preview a candidate and request a separate source review before approval.
- **Read local model news feed** opens one RSS, Atom or JSON Feed file up to 1 MiB. Check conflicting claims with the publisher. Headlines cannot authorize a transfer.
- In **Library**, use **Pin (protect)** to keep a revision protected or **Unpin** to lift that explicit pin. The retention preview honors persisted `[retention]` settings from the config file and deletes nothing. Choose **Run offline** on a preserved model to generate read-only runner hand-off commands (`llama.cpp`, `Ollama`, `LM Studio`, `Jan`, `vLLM`) without executing a runtime or modifying the vault.
- After **Verify files on this disk** matches a sealed copy, **Optional owner signature check** verifies `.modelprepper-bundle.sig.json` offline under `Allow legacy`, `PQ required`, or `Hybrid required` policy, with optional expected `key_id` or public key (64-hex Ed25519/key_id or 3904-hex ML-DSA-65) and optional offline trust anchor JSON.
- In **Settings**, **Verify offline recovery locator** can toggle **Inspect multi-locator recovery index (--index)** to check shared-origin false redundancy completely offline.
- **Linked tools** lets you choose a saved model and tool set, add a note and record the link. Verify the files separately. A saved link or even a successful integrity check cannot demonstrate offline use.

## Shortcuts and notices

With a vault open, no text field focused, and no dropdown popup open, press Ctrl (Cmd on macOS) plus 1 for Library, 2 for Add model, 3 for Saved reviews, 4 for Source events, or 5 for Settings. Ctrl/Cmd+R refreshes supported local views (Library, Saved reviews, Source events, Settings, Retention preview, Linked tools, and open Reviews). When no popup menu is open, plain Escape backs out of confirmations, offline previews, sub-forms, local-folder prompts, Settings edits, close prompts, and inspection/verification/retention/tool-links reports without committing changes. Tab and Shift+Tab walk controls with visible 2 px focus outlines, automatic scroll-to-focus inside the main scroll view, and contextual AccessKit labels on repeated buttons and dropdowns. Settings includes a glossary and CLI companion commands you can copy.

**Language (offline catalog)** remembers a choice among 50 languages for two notices, on Add model and **Verify offline recovery locator**. Controls stay in English. The locator check reads local JSON without contacting a mirror or granting approval. **About ModelPrepper** shows the desktop version. [Check for a desktop update](#check-for-a-desktop-update) only after you press the button.

In **Saved reviews**, open **Plan and disk identifiers** and choose **Copy plan ID**. Paste it into **Verify offline recovery locator** in Settings to compare selected file declarations. Leave the field empty to inspect the manifest alone. Even a complete match leaves the recovery link and witness signature unverified. Check any donor folder separately with `verify-local --config FILE --plan PLAN_ID --path FOLDER`.

The page stays visible with its controls disabled during a job. Verification counts files. Backup counts checks of the original and preparation of the second copy. **Stop after current file** can take several minutes for one large file. Retry verification from the beginning. Retry the same backup to recheck and reuse completed staged files. Once publication begins, let the final check finish before ejecting either disk.

Local file checks and copies show current file bytes. Tool jobs count files by phase, rebuild counts bundles per disk and snapshot verification counts bytes. These counters can restart for the next file or disk. Wait for the final result even when the bar reaches 100%.

If you close the window during a job, keep working or wait for the job to finish. A download can pause and close at a checkpoint. Resume from the same approved review. If a job fails, expand **Details** and remove private paths before sharing diagnostic text.

## First run

If the default configuration already exists, the app starts on **Open existing** and waits for you to choose **Open library**. Use **Browse...** or type the full path. The native picker fills in the field only. A Linux desktop without a working file chooser can use the text fields.

1. **New vault** lets you choose an empty folder or use the default in your home directory. Set a storage limit or leave it blank for a suggestion. Leave the reserve blank to keep 10% of available space up to 20 GB. Enter a size to override it. To keep a second copy, expand **Second disk (optional)** and enter the full path to an existing empty folder on another disk. You can also [add a disk later](#add-a-backup-disk). Confirm that the intended disks are mounted and leave them connected until setup finishes. The preview warns if the folders share a filesystem. Different filesystems can still share one device.
2. **Preview storage** checks the disk offline. Verify the destination, configuration file, staging location, reserve and limits. **Create empty vault** uses those amounts. If the disk changes, preview again.
3. **Open existing** opens a local configuration you trust. [Back up an older catalog](installation.md#before-upgrading) first. Opening it can upgrade the schema. If another writer is busy, wait for it to finish and retry.
4. **Library** refreshes the local catalog and disk status. Choose a recorded copy and **Verify files on this disk** to hash its files. A match checks the recorded identities. An imported baseline provides local consistency only. No verification here runs a model.
5. **Add model** accepts a public Hugging Face model page or repository name, version and optional GGUF path. **Preview offline** shows where the files would go. **Contact Hugging Face and save review** requests metadata and evidence for the selection. Inspect the pinned result in **Saved reviews**.

## Library and source events

[View the Library in light mode](assets/desktop-library-light.png) or [dark mode](assets/desktop-library.png).

Open **Library** to refresh the local catalog. The summary shows saved originals, watches and open publisher alerts. Storage shows optional backup counts. **Without backup** counts original plans without a recorded replica. A disconnected or damaged backup may still have a catalog record. Reconnect the disk and verify its files before relying on it.

Filter multiple copies by model, disk, origin, commit or plan. Combine words to narrow the list. Expand a revision for the exact ID. A local import can match its own recorded bytes without publisher verification. Saved models have no automatic expiration.

Open Library or select **Refresh** to see unresolved publisher alerts. Choose **Review source alerts** for details. **Source events** reads the access changes recorded by `watch`. Open events, resolved events and gaps after recovery have different meanings. An empty event list cannot tell you whether the publisher still has the model. Opening the page makes no network request.

## Keep tools offline

Choose **Keep tools offline** in Library. Expand **What should I save?** for five built-in checklists. The [outage guide](offline-tools.md) also covers partially available services. Select a dedicated folder of local runtime archives, dependencies, checksums and instructions. Give the set a short name. **Review files** hashes the contents. Check every path and the destination before **Copy listed files**. The original stays in place. These files appear under `local-tools/` with local-baseline provenance. ModelPrepper does not execute them. [Plan and test the complete kit](getting-started.md#keep-tools-offline).

### Restore tools

Find the original tool set in Library. Choose **Restore tools** and pick a parent folder outside the managed locations. **Review restore** checks the saved files and shows the new destination. Check the full list before **Create folder and copy files**. Only use a successfully restored folder. An interrupted copy may leave an incomplete folder. Choose a different parent to retry. Check publisher provenance and test offline before relying on an installer.

## Inspect GGUF files

After **Verify files on this disk** matches a GGUF copy with a bundle manifest, choose **Inspect GGUF**. You can enter a trusted template digest before inspecting. Read the layout and template result for each file. A verified copy can still have a changed template. [What inspection covers](getting-started.md#inspect-a-saved-gguf).

## Check for a desktop update

The narrow window shows the version in the top bar. The wide window shows it in the sidebar. Opening the window does not contact GitHub.

In Settings, **About ModelPrepper** states the version and license. Choose **Preview channel** or **Stable channel**, then **Check for updates**. That is the only time this window contacts GitHub Releases. Nothing is downloaded until you choose a folder and confirm.

The preview channel uses the newest prerelease among the 20 most recent releases and skips drafts and stable releases. The stable channel uses the latest stable release and refuses a prerelease. Until a stable release exists, that channel reports that none is published.

When a newer release is available, choose a folder and **Download verified archive**. ModelPrepper checks SHA-256 and SHA-512, then saves the archive. It does not replace the running program. Close ModelPrepper, back up the catalog, extract the archive to a new folder, and start that copy. On macOS, open the new `ModelPrepper.app`. On Windows, start `modelprepper-desktop.exe` from the new folder. Windows cannot replace a program that is still running.

A source build stays offline and tells you to rebuild with `cargo build --manifest-path desktop/Cargo.toml --locked --release`. The license, third-party notices, and `START-HERE.txt` shown here are the copies beside the executable. A source build keeps those files in the repository.

The CLI `update` command is separate and can replace the command-line program. See [user-run CLI updates](installation.md#user-run-cli-updates).

## Settings and scheduled checks

Use **Settings** to change the storage limit per disk, free-space reserve, weekly download limit, download hours or check frequency. Choose one value, select **Review change**, then **Confirm and save**. Changing policy can require a new download approval. The weekly limit applies to new payloads. Retries can read more.

**Download hours (UTC)** accepts a daily interval such as `22:00-06:00` or `always`. [Check how windows and retries work](getting-started.md#download-hours). A watch outside the window can still check source metadata.

![Editing storage and check preferences in a local Linux vault](assets/desktop-settings.png)

Choose **Show schedule preview** and check the proposed path from the standard installer location, or select the installed CLI executable. **Remember CLI path** saves your choice locally in `desktop-cli`. **Preview schedule** shows the proposed calendar, watch count, UTC download hours and timing advice. Expand **Paths and proposed files** to check the exact locations. The preview checks the file path without executing or authenticating the binary. Use a trusted CLI of the same version for installation.

Select **Check host timer** in Settings to compare the host schedule with the saved configuration without changing it. The Library shows the configured frequency and how many watches are in the configuration. It does not inspect a live scheduler. Use the separate CLI to [preview, install or remove the scheduled check](getting-started.md#check-timer). Reinstall after changing frequency. An installed job can run while the window is closed. A foreground desktop download still needs the window to stay open.

## Keep the reviewed files

1. In **Saved reviews**, inspect the commit, license evidence, selected and excluded files, disk, limits and network route. Reopen the review if the configuration changes. A blocked review explains what needs attention.
2. **Approve** opens a confirmation. Approval gives the desktop, CLI and any matching watch permission to transfer this exact selection under the vault limits. It creates no schedule. **Reject** is final for this plan. It removes permission for future transfers and leaves preserved copies in place.
3. **Download** opens a separate confirmation. Keep the app open. The transfer checks the grant again before proceeding. If connection limits changed, inspect the review before refreshing approval.
4. **Pause at next checkpoint** waits for a request boundary. Wait for the pause message before disconnecting a disk. Once publication begins it can finish. Pausing one foreground transfer leaves its grant, staged files and budget charge in place. A scheduled job can still use that grant.
5. To resume, reload the same approved review and select **Download** again with the original staging folder. The app rechecks the grant and uses the saved checkpoints. After publication, verify the recorded copy from **Library**.

Operations run off the drawing thread, one at a time. The app has no background download daemon. Use the [CLI](getting-started.md) with the same configuration for moves, imports without publisher proof, rescanning an existing catalog or scheduling.

## Keep files you already have

1. Open a matching **Saved review** and choose **Check a local folder**. Without a review, use **Add model** first. Saving a review contacts Hugging Face. Checking and copying with that review stay offline.
2. Paste the full path to the existing model folder, outside the catalog and managed volumes. **Check files offline** compares the selected files with the pinned inventory. Check the commit, license and any exclusions. A changed or missing required file blocks copying.
3. **Copy into vault** rechecks the matched selection. If an optional file appears or disappears, check again. The originals stay in place. No download approval is granted. A local copy verified against the publisher is recorded as `upstream-verified (local source)`.

## Add a backup disk

1. [Back up the catalog](#back-up-the-catalog) and save the matching configuration. Pause scheduled jobs. Connect the intended disk and create an empty folder on it, outside the catalog, downloads and model folders.
2. In **Library**, choose **Add backup disk**. Give it a unique name such as `offsite`, enter the full folder path and choose **Preview backup disk**.
3. Check the vault, folder and free space. In this Linux example both folders share a filesystem. A single disk failure could lose both copies. Even without a warning, check that the disks are physically separate.
4. Choose **Register backup disk**. Save a fresh catalog backup and configuration together. Now [choose models to copy](#keep-a-second-model-copy). Registration alone leaves the disk without any models.

If interrupted, reconnect the same disk and reopen **Library**. If the disk is still absent from the list, preview the same name and folder again. Leave identity markers in place. See the [registration contract](contracts.md#backup-disk-registration) for limits.

## Keep a second model copy

One verified original is the default. If a publisher access alert stays open and you have spare space, consider a backup of the models you use most. The [CLI estimate](replica-budget.md) can suggest a subset that fits.

1. Open **Library** with the original and backup volumes connected. On the preserved model choose **Check original for a second copy**. The app hashes the original before offering destinations.
2. Check the commit, verified size and folders. Choose **Copy and verify** on the intended disk. Two folders can be on the same physical device. Use separate media to protect against a disk failure.
3. Keep both disks connected until the receipt appears. A retry checks staged files again. The app leaves the original in place. **Verify files on this disk** on the backup entry can check the replica even when the original disk is disconnected, provided the catalog is accessible.

If the entire replica folder is missing, choose **Check original to retry a backup** on the original, then **Retry backup** on the recorded destination. Retry refuses to replace damaged files. Keep damaged copies separate and preserve the last working copy.

## Back up the catalog

Choose **Library**, then **Back up catalog**. The [CLI backup command](storage.md) performs the same operation. A snapshot includes private reviews and transfer grants. Use an encrypted disk you control.

1. Enter the full path to a new file in an existing private folder outside the catalog, downloads folder and model volumes. Check the vault ID and destination, then choose **Save catalog backup**.
2. Keep the SHA-256 checksum separately. The app checks database integrity before saving. It will refuse an existing file or a different vault.
3. Save the configuration separately and keep [verified replicas](storage.md) of the models. A snapshot contains no model files. Follow the [recovery procedure](headless-linux.md#recover-before-depending-on-the-archive) to restore it.

## Recover a missing catalog

First reconnect the catalog disk and stop any scheduled jobs. If a [private snapshot](headless-linux.md#recover-before-depending-on-the-archive) is available, restore that snapshot to retain reviews and history. The desktop rebuild is for a missing database with a trusted configuration and the original marked volumes.

1. Choose **Open existing** and enter the configuration file. Expand **Missing catalog?** and choose **Preview recovery**. Inspect the vault ID, catalog location, volume paths and disk IDs. This step reads the configuration and markers without creating a database.
2. Choose **Rebuild missing catalog** only after confirming that the catalog is gone. The app rechecks the configuration and markers, then reads the bundles and hashes their files. It refuses an existing database. Leave the disks connected.
3. Compare the recovered counts to a separate inventory. Keep all copies if you see **Partial recovery**. Inspect damaged files, conflicts and unbundled folders before using the [CLI recovery procedure](headless-linux.md#recover-before-depending-on-the-archive) for another scan or a backup-only recovery.
4. Open **Inspect recovered library** to verify a recovered model. Bundle recovery does not recreate grants or past publisher observations. Treat unknown history as a reason to keep a copy. A local adoption without a recovery bundle still needs its catalog snapshot or a new review.

## Validation

From `desktop/` run `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, `cargo audit` and `cargo deny --locked check`. Use `cargo run --locked -- --smoke-test` in a graphical session for an automatic launch and close. The [dependency review](https://github.com/blisspixel/ModelPrepper/issues/177) tracks platform-specific duplicate packages and accessibility dependency maintenance.

The first hosted checks build and test the window code on four targets and launch it on virtual Linux displays. Physical platform qualification, screen reader checks and installation testing remain open under [#150](https://github.com/blisspixel/ModelPrepper/issues/150).
