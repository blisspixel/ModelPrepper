# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep the models you care about on disks you control.**

> The knowledge of millions of writers, scientists, and programmers is now compressed into open AI models, and it can be gated, licensed away, or deleted quietly. ModelPrepper is a library for the age of AI: find, verify, and keep the models that carry human knowledge, on disks you own.

ModelPrepper provides a native Rust desktop app and command-line tool for keeping verified copies of open-weight AI models on your own disks, just in case access changes. You can verify a saved copy and rebuild your catalog offline. To know a model will work when you need it, [test it offline with the runtime you plan to use](docs/validation-drills.md#offline-task-and-restore). ModelPrepper needs no account, sends no telemetry, and runs without Python, Docker, a GPU, or a server.

[Agent skills](docs/agent-skills.md) can help you check backup gaps offline or research which models to keep using public sources. You choose what to save.

Run `modelprepper brief` for an offline check. The CLI can also [ask a trusted Ollama model to explain a snapshot](docs/getting-started.md#optional-ollama-explanation). Preview the counts before sending anything. The model cannot approve transfers or change the vault.

[First steps in 58 language and script variants](docs/start.md) are available offline in each desktop archive. Translations are drafts. Settings offers 50 languages for two notices on Add model and recovery locator verification. Controls remain in English.

## Why

This project holds that publishing and keeping code, mathematics, and model weights is free expression, and that people anywhere should be able to keep the tools they rely on without permission or surveillance. Access to knowledge has been cut off before, and pressure on open models is growing. Read the full stance, its history, and where things are headed in [why ModelPrepper exists](docs/why.md).

You are responsible for what you download, keep, run, and share, and for the laws that apply to you. This is not legal advice; see [responsibilities and limits](docs/notice.md).

## What it does

- **Plan for your hardware.** [Compare a lineup](docs/getting-started.md#choose-a-lineup-for-your-hardware) against a small laptop allowance or an archive budget. Choose the memory target of the computer that will run each model.
- **Verify and keep.** Pin a model to an exact commit, check its license evidence, approve it, and ModelPrepper downloads it in resumable segments, checks every file against the publisher's hashes, and seals it as an ordinary self-contained folder.
- **Watch.** Check for new commits on demand or set up a schedule. If a repository becomes unavailable, a revision goes missing, or access is restricted, ModelPrepper records the event and shows which copies it protects.
- **Check a headless vault.** [Inspect the Linux data mount and watch history](docs/headless-linux.md#check-a-system-watch-when-the-disk-is-missing) even when a disconnected disk prevents a scheduled check.
- **Check an access claim.** [Compare two dated checks of one pinned weight file](docs/getting-started.md#check-access-to-one-weight-file) without downloading it.
- **Keep what makes it usable.** [Save local runtime installers, dependencies and instructions](docs/getting-started.md#keep-tools-offline) alongside your models. Verify the files and try a real task offline.
- **Recover.** Saved models stay on disk when a publisher disappears or storage fills up. ModelPrepper does not automatically delete them. You can rebuild the catalog offline or keep an optional second copy elsewhere.
- **Stay in control.** `modelprepper settings` shows the quota, free-space reserve, weekly download cap, downloads folder, and check frequency in plain words, and `settings set quota 400GB` changes one. Model payload transfers need approval. Source reviews retrieve metadata and supporting evidence. There is no sharing service.

You can [install a preview](docs/installation.md#install-a-preview) on Linux, macOS (M1 or newer) or Windows. There is no stable binary release yet. [Implementation status](docs/implementation-status.md) lists exactly what works today and the [roadmap](docs/roadmap.md) what comes next.

## Desktop preview

[Download the native desktop preview](docs/desktop.md#download-the-preview) for Linux, Apple silicon Macs or Windows. Set up a vault, preview a model offline and inspect the publisher review. Approve the exact selection, then download, pause or resume it. Already have the files? Check a local folder against a saved review and copy matching files offline. In Settings, **Check for updates** contacts GitHub only after you press it and can save a verified archive. It does not replace the running program, and opening the window does not check. The desktop packages have no publisher signature. Use the CLI with the same vault for scheduling.

Choose **System**, **Light** or **Dark**. [Compare storage layouts](docs/storage-layouts.md) for a small removable drive, a laptop, a NAS or a large archive.

**Library** shows what you have saved, what you watch, publisher alerts and space used on the default disk. Filter by model, disk, revision or plan. These examples use small local test files on Linux.

[![Library showing saved models, tools and storage](docs/assets/desktop-library.png)](docs/assets/desktop-library.png)

[See setup, tool preservation and verification screenshots](docs/desktop.md#screenshots).

[Create a vault](docs/desktop.md#first-run) or open the configuration you already use with the CLI. [Settings](docs/desktop.md#settings-and-scheduled-checks) lets you review a change before saving. Set [download hours](docs/getting-started.md#download-hours) to keep payload transfers out of the day. **Source events** and [CLI alerts](docs/getting-started.md#publisher-alerts) report saved access changes without contacting publishers.

[What would you need for six months with unreliable internet?](docs/offline-tools.md) Open [Keep tools offline](docs/desktop.md#keep-tools-offline) or run `modelprepper tool-guide agent` for a local checklist. Save the installers, dependencies and instructions you need. **Restore tools** checks and copies them into a fresh folder without running anything.

For an optional extra copy, choose a second disk during setup or [add one later](docs/desktop.md#add-a-backup-disk) to [keep a verified replica](docs/desktop.md#keep-a-second-model-copy). [Back up the catalog](docs/desktop.md#back-up-the-catalog) separately to keep your reviews and decisions. If the database is lost, [rebuild offline](docs/desktop.md#recover-a-missing-catalog) from your disks.

On a server or a small device, run [`modelprepper brief`](docs/getting-started.md#local-briefing) for a local summary of disk space, saved access alerts and decisions waiting for review. No AI service is required.

[Compare workflows across the desktop, CLI and JSON](docs/workflows.md). See the [background check guide](docs/getting-started.md#check-timer) for unattended use.

## Quick start

You can [choose a network route](docs/getting-started.md#choose-a-network-route) before contacting a publisher. [Privacy on disk](docs/storage.md#privacy-on-disk) explains what the vault records locally.

**Already have a vault?** [Back up your catalog before upgrading](docs/installation.md#before-upgrading). Versions 0.5.0 through 0.16.0 use catalog schema 9. Versions 0.17.0 and later open and upgrade the catalog to schema 11. Keep the backup if you need to return to an older version.

For a new vault, install the preview and run `modelprepper setup`. On first launch in an interactive terminal, `modelprepper` alone also opens the preview. You can see where files would go and how much space is free before anything is written. To use a different disk, include `--root` with an empty folder on that disk.

Choose your own storage limit. This example creates an empty vault under your home folder and keeps 20 GB free on a disk with enough room. Use the same folder and reserve options you previewed.

    modelprepper setup --budget 400GB --reserve 20GB --yes
    modelprepper status

Paste a public Hugging Face model page or type its name. Check the disk, storage limit and network route offline. The model name is an example. Its availability and size are still unknown.

    modelprepper add Qwen/Qwen2.5-0.5B-Instruct

To contact Hugging Face and save a [source review](docs/source-reviews.md), repeat with `--review`. Check the pinned commit, license, selected files, size and any blockers. Downloading weights requires separate approval.

    modelprepper add Qwen/Qwen2.5-0.5B-Instruct --review

A verified copy tells you the selected files match. A [readiness check](docs/getting-started.md#check-offline-readiness) inspects a local recipe. Only an offline task run tests a particular model and runtime together. The current recipe checker accepts publisher safetensors text models. You can also [inspect GGUF structure and template digests](docs/getting-started.md#inspect-a-saved-gguf) without running the model. A preserved GGUF still needs its own offline test.

[Getting started](docs/getting-started.md) covers adopting a folder you already have, replicas, offline rebuild, watches, and the timer. [Installation](docs/installation.md) covers the native installers.

CLI examples include [setup](docs/assets/cli-setup.png), [adding a model](docs/assets/cli-add.png), [vault status](docs/assets/cli-status.png) and [all commands](docs/assets/cli-help.png).

## Documentation

| Use it | Understand it |
| --- | --- |
| [Getting started](docs/getting-started.md) | [Why ModelPrepper exists](docs/why.md) |
| [Installation](docs/installation.md) | [Project principles](intent.md) |
| [Implementation status](docs/implementation-status.md) | [Architecture](docs/architecture.md) |
| [Archival policies](docs/archive-policy.md) | [Contracts and reason codes](docs/contracts.md) |
| [Storage and recovery](docs/storage.md) | [Integrity and post-quantum readiness](docs/integrity.md) |
| [Headless Linux host](docs/headless-linux.md) | [Roadmap](docs/roadmap.md) |
| [Responsibilities and limits](docs/notice.md) | [Contributing](CONTRIBUTING.md) |

More: [product plan](docs/product.md), [user experience](docs/user-experience.md), [source reviews](docs/source-reviews.md), [preservation and offline readiness](docs/preservation.md), [quality and CI gates](docs/quality.md), [release gates](docs/release.md), [dependencies](docs/stack.md), [validation drills](docs/validation-drills.md), [model sources](docs/model-sources.md), [related projects](docs/related-projects.md), [CLI captures](docs/screenshots.md), and the optional [Omarchy bar chip](plugins/omarchy-presence/README.md).

## License

Code and documentation are [MIT licensed](LICENSE). Preserved models keep their own licenses. The software is provided as is, without warranty; a checksum does not make a model safe or runnable. Read the [full responsibilities and limits](docs/notice.md) before relying on it.
