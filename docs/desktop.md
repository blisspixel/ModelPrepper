# Native desktop preview

ModelPrepper Desktop opens a native Rust window on Linux, Apple silicon macOS and Windows. The first preview builds from source. The v0.6.0 release downloads contain the CLI only. Desktop uses [eframe](https://docs.rs/eframe/0.38.0/eframe/) with a native window, OpenGL rendering and AccessKit. It links the same vault library as the CLI. The separate Cargo workspace keeps the windowing dependencies out of headless installations.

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
