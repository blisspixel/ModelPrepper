# Contributing

ModelPrepper is an MIT-licensed Rust preservation utility under active development. Start with [AGENTS.md](AGENTS.md), then read the [current status](docs/implementation-status.md), [contracts](docs/contracts.md), [roadmap](docs/roadmap.md), and [user experience plan](docs/user-experience.md) before proposing broader features.

## Development

Install Rust using the pinned rust-toolchain.toml. The repository is Rust: the product, its tests, and the repository tooling in [xtask](xtask/), run as `cargo xtask <check>` (`cargo xtask --help` lists them). The installers are shell and PowerShell because they run before the binary exists. The only other language is the optional Omarchy widget, which is JavaScript because Omarchy plugins are; its tests run with Node 24 or newer. Markdown lint uses rumdl 0.4.2 (`cargo install --locked rumdl --version 0.4.2`). Do not add Python, Node packages, or other languages for tooling.

```text
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release
cargo xtask test-installers --binary target/release/modelprepper.exe
cargo xtask check-links
cargo xtask check-captures
rumdl check .
node --test tests/omarchy-presence.test.mjs
```

Coverage and dependency checks are documented in [quality.md](docs/quality.md). Owned Rust code must measure at least 80% line and branch coverage. Fault tests matter beyond the percentage. Ordinary tests require no credentials or real model weights.

Use target/release/modelprepper for installer tests on Linux/macOS. Test installers use temporary workspace directories, offline archives, and no PATH updates.

## Change expectations

Keep runtime dependencies small and justified. Reuse reviewed TLS, database, hash, and platform implementations. Avoid mandatory services, language runtimes, or inference servers.

Changes to identities, source selection, rights evidence, accounting, or publication need focused invariant and failure tests. Preserve versioned contracts or document an explicit migration. Keep current behavior separate from proposed behavior.

Update relevant docs and CLI captures when public behavior changes. Do not label a workflow, release artifact, platform, or recovery path as qualified without observed evidence. Keep commits free of credentials, model payloads, private paths, and generated build directories.

Explain the problem, resulting behavior, validation, and material limitations in a pull request. Small coherent changes are easier to review than unrelated cleanup.

## Help test offline use

Platform reports, translations and corrections to the [tool guides](docs/offline-tools.md) are welcome. Share the platform, software versions, missing dependency and a small public example when possible. Remove credentials, private paths and model inventories. Development and automated checks can continue independently of volunteer availability.

## Licensing

Contributions to the project's code and documentation are offered under the existing [MIT license](LICENSE). Do not contribute third-party artifacts without their required rights and notices. Model licenses remain separate from the software license.
