# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep the models you care about on disks you control.**

> The knowledge of millions of writers, scientists, and programmers is now compressed into open AI models, and it can be gated, licensed away, or deleted quietly. ModelPrepper is a library for the age of AI: find, verify, and keep the models that carry human knowledge, on disks you own.

ModelPrepper provides a native Rust desktop app and command-line tool for keeping verified copies of open-weight AI models on your own disks, just in case access changes. You can verify a saved copy and rebuild your catalog offline. To know a model will work when you need it, [test it offline with the runtime you plan to use](docs/validation-drills.md#offline-task-and-restore). ModelPrepper needs no account, sends no telemetry, and runs without Python, Docker, a GPU, or a server.

## Why

This project holds that publishing and keeping code, mathematics, and model weights is free expression, and that people anywhere should be able to keep the tools they rely on without permission or surveillance. Access to knowledge has been cut off before, and pressure on open models is growing. Read the full stance, its history, and where things are headed in [why ModelPrepper exists](docs/why.md).

You are responsible for what you download, keep, run, and share, and for the laws that apply to you. This is not legal advice; see [responsibilities and limits](docs/notice.md).

## What it does

- **Verify and keep.** Pin a model to an exact commit, check its license evidence, approve it, and ModelPrepper downloads it in resumable segments, checks every file against the publisher's hashes, and seals it as an ordinary self-contained folder.
- **Watch.** Check for new commits on demand or set up a schedule. If a repository becomes unavailable, a revision goes missing, or access is restricted, ModelPrepper records the event and shows which copies it protects.
- **Back up and rebuild.** Keep a verified second copy on another disk, and rebuild the catalog from your disks with the internet unreachable.
- **Stay in control.** `modelprepper settings` shows the quota, free-space reserve, weekly download cap, downloads folder, and check frequency in plain words, and `settings set quota 400GB` changes one. Model payload transfers need approval. Source reviews retrieve metadata and supporting evidence. There is no sharing service.

You can [install the v0.11.0 preview](docs/installation.md#install-a-preview) on Linux, macOS (M1 or newer) or Windows. There is no stable binary release yet. [Implementation status](docs/implementation-status.md) lists exactly what works today and the [roadmap](docs/roadmap.md) what comes next.

## Desktop preview

[Download the native desktop preview](docs/desktop.md#download-the-preview) for Linux, Apple silicon Macs or Windows. Set up a vault, preview a model offline and inspect the publisher review. Approve the exact selection, then download, pause or resume it. Already have the files? Check a local folder against a saved review and copy matching files offline. The desktop packages have no publisher signature. Use the CLI with the same vault for scheduling.

![Native ModelPrepper desktop window showing storage setup on Linux](docs/assets/desktop-setup.png)

With a saved review, the local check shows which files match and which will stay behind. This offline example skips an extra `notes.txt`.

![ModelPrepper Desktop checking a local folder against a saved review](docs/assets/desktop-local.png)

Choose a second disk during setup or [add one later from Library](docs/desktop.md#add-a-backup-disk) to [keep a verified replica](docs/desktop.md#keep-a-second-model-copy). [Back up the private catalog](docs/desktop.md#back-up-the-catalog) separately to save your reviews and decisions. If the database is lost, [rebuild the catalog offline](docs/desktop.md#recover-a-missing-catalog) from bundles on your disks. The app flags gaps in publisher history.

![Backup disk preview warning that two folders share a filesystem](docs/assets/desktop-disk.png)

[See the recovery preview and disk checks](docs/assets/desktop-recovery.png) before starting a rebuild.

Verify a copy to find damaged files. This example uses five tiny test files. Replacing one with different bytes of the same length produces a mismatch.

![Desktop verification identifies the changed weight file in an offline test vault](docs/assets/desktop-verify.png)

## Quick start

You can [choose a network route](docs/getting-started.md#choose-a-network-route) before contacting a publisher. [Privacy on disk](docs/storage.md#privacy-on-disk) explains what the vault records locally.

**Already have a vault?** [Back up your catalog before upgrading](docs/installation.md#before-upgrading). Versions 0.5.0 through 0.11.0 use catalog schema 9. Opening an earlier catalog upgrades it. Keep the backup if you need to return to an older version.

For a new vault, install the preview and run `modelprepper setup`. On first launch in an interactive terminal, `modelprepper` alone also opens the preview. You can see where files would go and how much space is free before anything is written. To use a different disk, include `--root` with an empty folder on that disk.

![Offline setup preview with a 1 GB example budget and 1 GB reserve on a small test disk](docs/assets/cli-setup.png)

Choose your own storage limit. This example creates an empty vault under your home folder and keeps the default 20 GB free. Use the same folder and reserve options you previewed.

    modelprepper setup --budget 400GB --yes
    modelprepper status

Paste a public Hugging Face model page or type its name. Check the disk, storage limit and network route offline. The model name is an example. Its availability and size are still unknown.

    modelprepper add Qwen/Qwen2.5-0.5B-Instruct

![Offline model preview showing the requested source, network route and local disk before publisher contact](docs/assets/cli-add.png)

To contact Hugging Face and save a [source review](docs/source-reviews.md), repeat with `--review`. Check the pinned commit, license, selected files, size and any blockers. Downloading weights requires separate approval.

    modelprepper add Qwen/Qwen2.5-0.5B-Instruct --review

A verified copy tells you the selected files match. A [readiness check](docs/getting-started.md#check-offline-readiness) inspects a local recipe. Only an offline task run tests a particular model and runtime together. The current recipe checker accepts publisher safetensors text models. A preserved GGUF needs its own separate test.

[Getting started](docs/getting-started.md) covers adopting a folder you already have, replicas, offline rebuild, watches, and the timer. [Installation](docs/installation.md) covers the native installers.

![Offline status for a new vault with a mounted disk and no models yet](docs/assets/cli-status.png)

[See all commands](docs/assets/cli-help.png)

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
