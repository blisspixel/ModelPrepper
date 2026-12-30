# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep verified copies of open-weight AI models on disks you own.**

[Install](docs/installation.md) | [Desktop App](docs/desktop.md) | [Quick Start](#quick-start) | [Interfaces](docs/interfaces.md) | [Implementation status](docs/implementation-status.md) | [Roadmap](docs/roadmap.md)

ModelPrepper is a native Rust CLI and desktop application for preserving open-weight AI models on storage you control. It pins public Hugging Face commits, checks license evidence and file digests, resumes interrupted transfers and seals self-contained folders. You can rebuild the catalog offline from those folders.

**One verified local copy is the default.** Losing publisher access never triggers deletion. If space allows, consider a second copy of the models you would find hardest to replace. [Estimate what fits](docs/replica-budget.md) before committing disk space.

There are no user accounts, no telemetry, and no required Python, Docker, GPU, or background server.

![ModelPrepper native desktop Library showing realistic synthetic preserved models, backup volume, and storage health](docs/assets/desktop-library.png)

*Native desktop Library using realistic synthetic vault data. See [light mode](docs/assets/desktop-library-light.png) and the [desktop guide](docs/desktop.md).*

## Trust boundary and flow

Approving a saved review grants permission to transfer its exact files. Run `fetch` or a configured `watch` pass to use that grant.

Source builds after v0.28.0 also offer [keep](docs/keep.md). Preview one model page or a preferences file offline. Add `--apply` to authorize one collection pass within your limits. Each eligible transfer gets an exact grant without a separate prompt. New seals from `keep` get a protection pin.

For long downloads, [schedule discovery separately](docs/keep.md#scan-while-a-download-is-running). `keep --scan-to` with `--apply` saves only publisher metadata. A later `keep --from-inbox` pass with `--apply` rechecks queued commits before transferring eligible files. Both commands run once. Your host controls how often they repeat.

```text
  preview (offline) ---> review (metadata + terms) ---> decide --decision approve ---> fetch / watch ---> verify-sealed
```

Already have the files? [Verify an existing folder](docs/getting-started.md#verify-a-copy-you-already-have) against a saved review offline. `adopt` records the matched files as `upstream-verified (local source)`. Use `import` for a `local-baseline` when publisher proof is unavailable.

### Safeguards

- Previews, metadata reviews and closing a window never approve or start downloads.
- Access changes, rejected reviews and full disks leave saved copies in place.
- Sealing, hashing, verification, import and replication never follow directory symlinks.
- ModelPrepper never ranks models by popularity or evaluation scores, syncs shared collections online or exposes write access over MCP.
- A matching digest alone cannot prove a model runs offline. Test each preserved copy with its runtime in a [validation drill](docs/validation-drills.md#offline-task-and-restore).

## Interfaces at a glance

| Surface | Mode | Entrypoint |
| --- | --- | --- |
| CLI & JSON | Full setup, source reviews, approvals, fetch, watch, verification, rebuild, offline tools | `modelprepper <command>` |
| Terminal view | Keyboard-first read-only inspector (no catalog migrations) | `modelprepper tui` |
| Desktop app | Native Rust GUI (`eframe` + AccessKit) for Linux, macOS Apple silicon, Windows x64 | [Desktop archives](docs/desktop.md) |
| Agent integration | Read-only MCP stdio JSON-RPC server (13 read-only tools in source, 12 in v0.28.0), `--print-config`, and workspace skill | `modelprepper mcp` |

## Why

> The knowledge of millions of writers, scientists, and programmers is now compressed into open AI models, and it can be gated, licensed away, or deleted quietly. ModelPrepper is a library for the age of AI: find, verify, and keep the models that carry human knowledge, on disks you own.

Open code and weights support free expression. Keeping your own copy helps preserve access. A change in publisher access does not establish why a model disappeared. You are responsible for what you download, keep, run and share, including licenses, export controls and local law. Read [why ModelPrepper exists](docs/why.md) and [responsibilities and limits](docs/notice.md).

## Capabilities

- **Plan for your hardware.** Compare a candidate lineup against RAM, storage quota, and reserve limits offline (`add --starter`, `lineup`, `budget`, `kit`). The starter list is dated. For fresh leads, request a [bounded publisher snapshot](docs/contracts.md#bounded-paginated-hugging-face-discovery) explicitly.
- **Verify and keep.** Pin a public repository revision to its exact commit, inspect saved license and policy evidence, record manual approval, download in resumable ranged segments, verify SHA-256 and SHA-512 digests, and seal an ordinary folder you can read without ModelPrepper.
- **Watch and preserve history.** Run bounded passes over configured `[[watches]]` or generate host scheduler units (`schedule preview` / `install` / `remove`). Open publisher access changes are recorded locally (`alerts`) without removing saved copies.
- **Check what survives a disk failure.** [Compare local recipes](docs/survival.md) with `survival` to find common storage dependencies and matching runtime copies. The check does not run a model.
- **Check offline readiness and local runtimes.** Save curated runtime installers and task notes as data (`keep-tools` / `restore-tools`), link models to saved tool sets (`link-tools`), inspect GGUF headers (`inspect-gguf`) and Safetensors headers plus chat templates (`inspect-safetensors`) offline, export isolated read-only runtime views (`view-export`), generate quoted offline runner commands (`runner` for `llama-cpp`, `ollama`, `lm-studio`, `jan`, `vllm`), inspect local Ollama stores (`local list`), and check retained files (`readiness` for both `publisher-safetensors-text-v1` and `selected-gguf-v1`).
- **Recover, scrub, and isolate failures.** Adopt verified local copies (`verify-local`, `adopt`), seed unchanged files from verified custody copies on new revisions, replicate across separate physical disks (`add-volume`, `replica`), scrub cold storage offline (`scrub`), repair damaged bundles from verified replicas (`repair`) or single-drive Reed-Solomon parity sidecars (`parity`), sign bundles and drill receipts offline (`sign` with `ed25519`, FIPS 204 `ml-dsa-65`, and hybrid chains; see [post-quantum signing](docs/post-quantum-signing.md)), export and verify RFC 8493 BagIt packages (`export-bagit`, `verify-bagit`, `import-bagit`), diff saved status snapshots (`vault-diff`), snapshot or restore the catalog SQLite database (`catalog-backup`, `catalog-restore`, including optional `MPENC001` encryption), and rebuild from volume manifests offline (`rebuild`).
- **Optional encrypted archive.** [Export a selected kit](docs/optional-archive.md), encrypt locally and use an existing private bucket or the example AWS and Azure templates. Cloud storage is optional and external.
- **Check a headless server or weight link.** Inspect [headless Linux data mounts and watch events](docs/headless-linux.md) even when a disk is offline, run path-free local summaries (`brief`) or explicit loopback Ollama explanations (`explain`), check single weight availability (`scout`), and [inspect local RSS, Atom and JSON feeds](docs/news-check.md) (`news-check`) or recovery locators (`verify-locator`).

### Track new releases and moved files

The [v0.28.0 prerelease](https://github.com/blisspixel/ModelPrepper/releases/tag/v0.28.0) can save and replay publisher snapshots. The following workflow needs a newer [source build](#install-and-build). Check `modelprepper --help` for the commands your copy supports.

1. [Save chronological snapshots](docs/contracts.md#compare-discovery-snapshots) with `discover-hub --sort created` for new repositories or `--sort modified` for edits. [Preview a refresh](docs/contracts.md#refresh-publisher-scans) with `discovery-refresh`. Only `--check` contacts the publisher during a refresh. Add [`--monitor`](docs/contracts.md#monitor-a-refresh-in-one-pass) to save combined alerts in the same pass.
2. Use [`discovery-inbox`](docs/contracts.md#discovery-inbox) offline to see which exact commits already have a review or recorded copy. Use `--known-repos --reviewable` for unrecorded pins on familiar repositories with consistent public observations. Omit `--known-repos` for wider discovery. Use [`discovery-history`](docs/contracts.md#discovery-history) to trace gaps and returns across saved runs. A missing repository may have fallen outside the page limit. Use [`discovery-monitor`](docs/contracts.md#discovery-monitor) with `--config config.toml --fail-on-recorded-change` for alerts about repositories already in the vault.
3. Save `resolve --json` reports for the exact commits while they are accessible. A snapshot alone lacks the file inventory. Use [`compare-inventories`](docs/contracts.md#compare-pinned-inventories) to inspect changes to weights, supporting files and terms. Compare against the revision on disk and use `--select` with a GGUF shard to include its whole split set.
4. If files move, use [`locate-weights`](docs/contracts.md#locate-weights-across-saved-inventories) offline to find matching SHA-256 and size claims across saved inventories. Check vision projectors separately with `--role projector`. [Compare saved access evidence](docs/recovery-evidence.md) against a candidate pin. Confirm access, terms and actual bytes before relying on a replacement.
5. For several missing sources, [compare recovery candidates](docs/recovery-candidates.md) to see whether a single pin covers both weights and projectors. For open watch alerts, [estimate a subset](docs/replica-budget.md) that fits your spare capacity.

## Native desktop app

The native desktop app wraps the same Rust library as the CLI for Linux x64/ARM64 (`glibc 2.39+`, tested on Ubuntu 24.04 LTS / Debian 13+), Apple silicon macOS, and Windows x64, with full keyboard navigation (`Ctrl/Cmd+1-5`, `Ctrl/Cmd+R`, popup-safe `Esc`, `Tab` scroll-to-focus) and 50 offline notice languages ([first steps](docs/start.md)). See [desktop guide and screenshots](docs/desktop.md).

## Install and build

The commands below use the installer on `main` to install the `v0.28.0` preview. See [installation](docs/installation.md) for checksums, offline archives and catalog backups. The newer installer scripts can also [verify build provenance before extraction](docs/installation.md#verify-release-provenance-before-extraction) against a source commit you reviewed. That option needs GitHub access even for a local archive. Review [local traces and disk encryption](docs/storage.md#local-traces-disk-encryption-and-wiping) before choosing storage.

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

**1. Preview the vault.** Adjust the example budget and reserve to fit your disk. Add `--yes` only when the paths and limits look right. Setup creates an empty vault without starting downloads or timers.

```sh
modelprepper setup --budget 400GB --reserve 20GB
modelprepper setup --budget 400GB --reserve 20GB --yes
modelprepper status
```

**2. Inspect a model.** The first command previews the request offline. The second contacts the publisher and saves a source review. The last lists saved reviews offline.

```sh
modelprepper add Qwen/Qwen2.5-0.5B-Instruct
modelprepper add Qwen/Qwen2.5-0.5B-Instruct --review
modelprepper proposals list
```

**3. Check the saved evidence.** Replace `ID` in `modelprepper proposals show --plan ID` with the full plan ID. Review the commit, selected files, license evidence, destination and blockers. Stop here to keep the decision pending, or follow [approval and download](docs/getting-started.md#download-a-model). Use `modelprepper tui` for a read-only overview.

See [getting started](docs/getting-started.md) for local folder adoption, GGUF inspection, replicas, catalog recovery, watches, and timers, or view captured CLI examples: [setup](docs/assets/cli-setup.png), [adding a model](docs/assets/cli-add.png), [vault status](docs/assets/cli-status.png), and [all commands](docs/assets/cli-help.png).

## What's next and why

The `v0.28.0` preview includes core preservation, verification, recovery, post-quantum owner signing, dual-checksum installers and dry-run retention. Automatic deletion stays disabled.

The [roadmap](docs/roadmap.md#whats-next-and-why) tracks dependency checks, clean-machine installs, independent-media recovery and desktop accessibility tests. Hosted CI alone cannot demonstrate a successful offline restore on another machine. See the [validation drills](docs/validation-drills.md) for the evidence still needed before stable `v1.0.0`.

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
