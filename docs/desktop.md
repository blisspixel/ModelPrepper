# Native desktop preview

ModelPrepper Desktop opens a native Rust window on Linux, Apple silicon macOS and Windows. The desktop and CLI use the same configuration and catalog. Desktop uses [eframe](https://docs.rs/eframe/0.38.0/eframe/) with a native window and AccessKit. Windows uses wgpu with Direct3D support. Linux and macOS use OpenGL. It links the same vault library as the CLI. The separate Cargo workspace keeps the windowing dependencies out of headless installations.

## Download the preview

Choose a desktop archive from [v0.7.0](https://github.com/blisspixel/ModelPrepper/releases/tag/v0.7.0). The CLI installers install only the command-line program.

| Computer | Desktop archive | Open after extraction |
| --- | --- | --- |
| Apple silicon Mac | [macOS ARM64](https://github.com/blisspixel/ModelPrepper/releases/download/v0.7.0/modelprepper-v0.7.0-desktop-aarch64-apple-darwin.tar.gz) | `ModelPrepper.app` |
| Windows x64 | [Windows ZIP](https://github.com/blisspixel/ModelPrepper/releases/download/v0.7.0/modelprepper-v0.7.0-desktop-x86_64-pc-windows-msvc.zip) | `modelprepper-desktop.exe` |
| Linux x64 | [Linux x64](https://github.com/blisspixel/ModelPrepper/releases/download/v0.7.0/modelprepper-v0.7.0-desktop-x86_64-unknown-linux-gnu.tar.gz) | `./modelprepper-desktop` |
| Linux ARM64 | [Linux ARM64](https://github.com/blisspixel/ModelPrepper/releases/download/v0.7.0/modelprepper-v0.7.0-desktop-aarch64-unknown-linux-gnu.tar.gz) | `./modelprepper-desktop` |

These portable previews have GitHub build attestations and checksums. They have no Apple Developer ID, notarization or Windows publisher signature. Your OS may refuse to open them. Keep system protections enabled and build from source if needed. Linux requires a graphical session and OpenGL. On Ubuntu with X11, install `libxkbcommon-x11-0`.

1. Compare the downloaded file with its exact entry in the release's `SHA256SUMS`. For example, use `sha256sum` on Linux, `shasum -a 256` on macOS or `Get-FileHash` in PowerShell. Stop on any mismatch.
2. To check build provenance with GitHub CLI, run `gh attestation verify FILE -R blisspixel/ModelPrepper --source-ref refs/tags/v0.7.0 --signer-workflow blisspixel/ModelPrepper/.github/workflows/release.yml` with the archive filename in place of `FILE`.
3. Extract to a new folder outside the vault. Keep the accompanying licenses and notices. [Back up the catalog](installation.md#before-upgrading) before opening an existing vault.
4. To upgrade, close the app and extract the replacement separately. Removing the app folder leaves your config, catalog and models in their own locations.

## Run from a checkout

Install the [Rust toolchain](../rust-toolchain.toml) through rustup. On Linux use a graphical X11 or Wayland session with OpenGL, xkbcommon (including `libxkbcommon-x11-0` for X11 on Ubuntu) and the development packages listed in the [desktop CI job](../.github/workflows/ci.yml). From the repository root run

```text
cargo run --locked --manifest-path desktop/Cargo.toml
```

The desktop config field uses the [CLI defaults](getting-started.md#configure-and-adopt-storage), including `MODELPREPPER_CONFIG`. Use an absolute path. Opening the window does not open a catalog, contact a publisher, enable a timer or check for updates.

## First run

1. **New vault** lets you choose an empty folder or use the default in your home directory. Set a storage limit or leave it blank for a suggestion. Change the free-space reserve as needed.
2. **Preview storage** checks the disk offline. Verify the destination, configuration file, staging location, reserve and limits. **Create empty vault** uses those amounts. If the disk changes, preview again.
3. **Open existing** opens a local configuration you trust. [Back up an older catalog](installation.md#before-upgrading) first. Opening it can upgrade the schema. If another writer is busy, wait for it to finish and retry.
4. **Library** refreshes the local catalog and disk status. Choose a recorded copy and **Verify files on this disk** to hash its files. A match checks the recorded identities. An imported baseline provides local consistency only. No verification here runs a model.
5. **Add model** accepts a public Hugging Face model page or repository name, version and optional GGUF path. **Preview offline** shows where the files would go. Only **Contact Hugging Face and save review** requests metadata and evidence. Inspect the pinned result in **Saved reviews**.

Opening a catalog or rechecking files can take time. Operations run off the drawing thread, one at a time. Keep the window open while it is busy. For transfer approval, fetching, local adoption, replica creation, recovery or scheduling, use the [CLI](getting-started.md) with the same configuration. A saved approval is historical and grants can expire.

## Validation

From `desktop/` run `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, `cargo audit` and `cargo deny --locked check`. Use `cargo run --locked -- --smoke-test` in a graphical session for an automatic launch and close. The [dependency review](https://github.com/blisspixel/ModelPrepper/issues/177) tracks platform-specific duplicate packages and accessibility dependency maintenance.

The first hosted checks build and test the window code on four targets and launch it on virtual Linux displays. Physical platform qualification, screen reader checks, signing and installers remain open under [#150](https://github.com/blisspixel/ModelPrepper/issues/150).
