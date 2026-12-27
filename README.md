# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep verified copies of open-weight AI models on disks you own.**

[Install](docs/installation.md) | [Desktop App](docs/desktop.md) | [Quick Start](#quick-start) | [Interfaces](docs/interfaces.md) | [Contracts](docs/contracts.md) | [Roadmap](docs/roadmap.md)

ModelPrepper is a native Rust command-line utility and desktop application for personal preservation of open-weight AI models on storage you control. It pins public Hugging Face commits, verifies license evidence and file digests, downloads in resumable segments after your explicit approval, seals self-contained folders, keeps verified replicas across separate disks, and rebuilds its SQLite catalog offline from on-disk bundles.

There are no user accounts, no telemetry, and no required Python, Docker, GPU, or background server.

![ModelPrepper native desktop Library showing realistic synthetic preserved models, backup volume, and storage health](docs/assets/desktop-library.png)

*Native desktop Library using realistic synthetic vault data. See [light mode](docs/assets/desktop-library-light.png) and the [desktop guide](docs/desktop.md).*

## Trust boundary and flow

Every step stays separate on purpose:

```text
  preview (offline) ---> review (metadata + terms) ---> decide --decision approve ---> fetch / watch ---> verify-sealed / replica
```

What ModelPrepper never does:

- Never auto-approves or starts downloads from a preview, a metadata review, or closing a window.
- Never deletes saved model copies when upstream access changes, a review is rejected, or disk space fills.
- Never follows directory symlinks when sealing, hashing, verifying, importing, or replicating files.
- Never ranks models by popularity or evaluation scores, syncs shared collections online, or exposes write access over MCP.
- Never treats file hash verification alone as proof a model runs offline; test each preserved copy with its runtime via a [validation drill](docs/validation-drills.md#offline-task-and-restore).

## Interfaces at a glance

| Surface | Mode | Entrypoint |
| --- | --- | --- |
| CLI & JSON | Full setup, source reviews, approvals, fetch, watch, verification, rebuild, offline tools | `modelprepper <command>` |
| Terminal view | Keyboard-first read-only inspector (no catalog migrations) | `modelprepper tui` |
| Desktop app | Native Rust GUI (`eframe` + AccessKit) for Linux, macOS Apple silicon, Windows x64 | [Desktop archives](docs/desktop.md) |
| Agent integration | Read-only MCP stdio JSON-RPC server (12 read-only tools), `--print-config`, and workspace skill | `modelprepper mcp` |

## Why

> The knowledge of millions of writers, scientists, and programmers is now compressed into open AI models, and it can be gated, licensed away, or deleted quietly. ModelPrepper is a library for the age of AI: find, verify, and keep the models that carry human knowledge, on disks you own.

Access to code, weights, and documentation can disappear without notice. ModelPrepper prioritizes durability, inspectability, and offline recovery on hardware you own. Read [why ModelPrepper exists](docs/why.md) and [responsibilities and limits](docs/notice.md) before relying on an archive.

## Capabilities

Source builds after v0.28.0 can [refresh saved publisher scans](docs/contracts.md#refresh-publisher-scans), [match sightings to saved reviews and copies](docs/contracts.md#discovery-inbox) and [inspect file changes offline](docs/contracts.md#compare-pinned-inventories). Check which exact commits you have already reviewed and whether a new commit changed weights, supporting files or terms.

- **Plan for your hardware.** Compare a candidate lineup against RAM, storage quota, and reserve limits offline (`add --starter`, `lineup`, `budget`, `kit`), plus bounded opt-in Hugging Face search (`discover-hub`).
- **Verify and keep.** Pin a public repository revision to its exact commit, inspect saved license and policy evidence, record manual approval, download in resumable ranged segments, verify SHA-256 and SHA-512 digests, and seal an ordinary folder you can read without ModelPrepper.
- **Watch and preserve history.** Run bounded passes over configured `[[watches]]` or generate host scheduler units (`schedule preview` / `install` / `remove`). Open publisher access changes are recorded locally (`alerts`) without removing saved copies.
- **Check offline readiness and local runtimes.** Save curated runtime installers and task notes as data (`keep-tools` / `restore-tools`), link models to saved tool sets (`link-tools`), inspect GGUF headers (`inspect-gguf`) and Safetensors headers plus chat templates (`inspect-safetensors`) offline, export isolated read-only runtime views (`view-export`), generate quoted offline runner commands (`runner` for `llama-cpp`, `ollama`, `lm-studio`, `jan`, `vllm`), inspect local Ollama stores (`local list`), and check retained files (`readiness` for both `publisher-safetensors-text-v1` and `selected-gguf-v1`).
- **Recover, scrub, and isolate failures.** Adopt verified local copies (`verify-local`, `adopt`), seed unchanged files from verified custody copies on new revisions, replicate across separate physical disks (`add-volume`, `replica`), scrub cold storage offline (`scrub`), repair damaged bundles from verified replicas (`repair`) or single-drive Reed-Solomon parity sidecars (`parity`), sign bundles and drill receipts offline (`sign` with `ed25519`, FIPS 204 `ml-dsa-65`, and hybrid chains; see [post-quantum signing](docs/post-quantum-signing.md)), export and verify RFC 8493 BagIt packages (`export-bagit`, `verify-bagit`, `import-bagit`), diff saved status snapshots (`vault-diff`), snapshot or restore the catalog SQLite database (`catalog-backup`, `catalog-restore`, including optional `MPENC001` encryption), and rebuild from volume manifests offline (`rebuild`).
- **Check a headless server or weight link.** Inspect [headless Linux data mounts and watch events](docs/headless-linux.md) even when a disk is offline, run path-free local summaries (`brief`) or explicit loopback Ollama explanations (`explain`), check single weight availability (`scout`), and inspect local RSS/Atom/JSON feeds (`news-check`) or recovery locators (`verify-locator`).

## Native desktop app

The native desktop app wraps the same Rust library as the CLI for Linux x64/ARM64 (`glibc 2.39+`, tested on Ubuntu 24.04 LTS / Debian 13+), Apple silicon macOS, and Windows x64, with full keyboard navigation (`Ctrl/Cmd+1-5`, `Ctrl/Cmd+R`, popup-safe `Esc`, `Tab` scroll-to-focus) and 50 offline notice languages ([first steps](docs/start.md)). See [desktop guide and screenshots](docs/desktop.md).

## Install and build

Current `v0.x` previews publish checksummed artifacts and GitHub build attestations as prereleases (`v0.28.0`). Clean-machine multi-OS and physical media drills remain tracked in [roadmap](docs/roadmap.md). See [installation](docs/installation.md) for checksum verification, offline archive flags, [local traces and disk encryption](docs/storage.md#local-traces-disk-encryption-and-wiping), and catalog backup instructions before upgrading.

- **Windows PowerShell (CLI):**

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/blisspixel/ModelPrepper/main/install.ps1))) -Version v0.28.0
```

- **Linux / macOS Apple silicon (CLI):**

```sh
curl -fsSL https://raw.githubusercontent.com/blisspixel/ModelPrepper/main/install.sh | sh -s -- --version v0.28.0
```

- **Build from source** with the [pinned Rust toolchain](rust-toolchain.toml):

```sh
cargo build --locked --release
cargo run --locked --manifest-path desktop/Cargo.toml
```

## Quick start

> Already have a vault? [Back up your catalog before upgrading](docs/installation.md#before-upgrading). Versions 0.5.0 through 0.16.0 use catalog schema 9; versions 0.17.0 through 0.22.0 use schema 11; version 0.23.0 and later upgrade the catalog to schema 12.

1. Preview and initialize an empty vault (never starts downloads or timers):

```sh
modelprepper setup
modelprepper setup --budget 400GB --reserve 20GB --yes
modelprepper status
```

1. Preview a public model offline, then inspect metadata and license evidence explicitly:

```sh
modelprepper add Qwen/Qwen2.5-0.5B-Instruct
modelprepper add Qwen/Qwen2.5-0.5B-Instruct --review
```

1. Open the read-only terminal view or agent adapter:

```sh
modelprepper tui
modelprepper mcp
```

See [getting started](docs/getting-started.md) for local folder adoption, GGUF inspection, replicas, catalog recovery, watches, and timers, or view captured CLI examples: [setup](docs/assets/cli-setup.png), [adding a model](docs/assets/cli-add.png), [vault status](docs/assets/cli-status.png), and [all commands](docs/assets/cli-help.png).

## What's next and why

Core preservation, verification, recovery, post-quantum owner signing, dual-checksum installers, and dry-run retention are shipped through preview `v0.28.0`. The remaining work is ordered by risk before stable `v1.0.0`:

1. **Clean-machine multi-OS and physical-media drills first (`#107`, `#112`, `#29`, `#80`, `#137`).** Hosted CI builds and tests every platform, but stable `v1.0.0` requires real Windows `x64` and macOS Apple silicon install/rollback/proxy checks, detached-disk recovery, measured `workspace_bytes`, and independent-media offline task restores.
2. **Desktop `v1.0` qualification next (`#150`, `#224`, `#136`).** Manual keyboard, 200% scaling, and AccessKit screen-reader checks across Windows, macOS, and Linux, plus optional non-Linux GPU VRAM probing and owner sign-off, gate removing the preview label.
3. **Automatic retention only after recovery is proven (`#140`, `#134`).** `[retention]` parity is complete across CLI, MCP, Desktop, and TUI, while automatic deletion stays off until cross-OS independent-media recovery passes and the owner signs off so the last verified copy is never silently lost.
4. **Independent extensions and dependency maintenance (`#260`, `#151`, `#19`, `#148`, `#177`).** Long-horizon PQ validation, optional MCP/TUI ergonomics, and the optional Omarchy presence chip progress independently of `v1.0.0`; dependency holds `#148` and `#177` are due for review before `2027-03-12`.

See the full sequence and rationale in the [roadmap](docs/roadmap.md#whats-next-and-why).

## Documentation

| Use and Deploy | Interfaces and Policy | Architecture and Specs |
| --- | --- | --- |
| [Installation](docs/installation.md) | [Interfaces (CLI, TUI, MCP)](docs/interfaces.md) | [Architecture](docs/architecture.md) |
| [Getting started](docs/getting-started.md) | [Workflow comparison](docs/workflows.md) | [Contracts and reason codes](docs/contracts.md) |
| [Desktop guide](docs/desktop.md) | [Source reviews](docs/source-reviews.md) | [Integrity and hashes](docs/integrity.md) |
| [Headless Linux host](docs/headless-linux.md) | [Archival policies](docs/archive-policy.md) | [Implementation status](docs/implementation-status.md) |
| [Offline tools](docs/offline-tools.md) | [Storage and recovery](docs/storage.md) | [Roadmap](docs/roadmap.md) |
| [Validation drills](docs/validation-drills.md) | [Agent skills](docs/agent-skills.md) | [Why ModelPrepper exists](docs/why.md) |

See [Model source catalog](docs/model-sources.md), [Responsibilities and limits](docs/notice.md), [Project principles](intent.md), and [Contributing](CONTRIBUTING.md).

## License

MIT. See [LICENSE](LICENSE) and [responsibilities and limits](docs/notice.md).
