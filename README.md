# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep the models you care about on disks you control.**

> In [1933](https://encyclopedia.ushmm.org/content/en/article/book-burning), Germany's new regime burned books to control what people could read and think. Today, the knowledge of millions of writers, scientists, and programmers is compressed into open AI models, and it can be gated, licensed away, or deleted far more quietly than a bonfire. ModelPrepper is a library for the age of AI: find, verify, and keep the models that carry human knowledge, so no one can burn them.

ModelPrepper is a native command-line tool that keeps complete, verified copies of open-weight AI models on your own disks, so they stay usable if a publisher disappears, a host changes its terms, or access is restricted. It needs no account, sends no telemetry, and runs without Python, Docker, a GPU, or a server.

## Why

This project holds that publishing and keeping code, mathematics, and model weights is free expression, and that people anywhere should be able to keep the tools they rely on without permission or surveillance. Access to knowledge has been cut off before, and pressure on open models is growing. Read the full stance, its history, and where things are headed in [why ModelPrepper exists](docs/why.md).

You are responsible for what you download, keep, run, and share, and for the laws that apply to you. This is not legal advice; see [responsibilities and limits](docs/notice.md).

## What it does

- **Verify and keep.** Pin a model to an exact commit, check its license evidence, approve it, and ModelPrepper downloads it in resumable segments, checks every file against the publisher's hashes, and seals it as an ordinary self-contained folder.
- **Watch.** Check watched models daily for new commits and record when a publisher removes, hides, or gates one; the copies you have are protected.
- **Back up and rebuild.** Keep a verified second copy on another disk, and rebuild the catalog from your disks with the internet unreachable.
- **Stay in control.** `modelprepper settings` shows the quota, free-space reserve, weekly download cap, downloads folder, and check frequency in plain words, and `settings set quota 400GB` changes one. Nothing downloads without your approval and nothing uploads.

There is no stable binary release yet. [Implementation status](docs/implementation-status.md) lists exactly what works today and the [roadmap](docs/roadmap.md) what comes next.

## Quick start

Build from source with the pinned Rust toolchain, then create and check a vault:

    git clone https://github.com/blisspixel/ModelPrepper.git
    cd ModelPrepper
    cargo build --locked --release
    cargo run --locked --release -- config init --output config.local.toml --catalog catalog --volume models
    cargo run --locked --release -- init --config config.local.toml
    cargo run --locked --release -- status --config config.local.toml

Look at a public model without downloading its weights:

    cargo run --locked --release -- resolve --repo Qwen/Qwen2.5-0.5B-Instruct --revision main

[Getting started](docs/getting-started.md) walks through every workflow: adopting a folder you already have, replicas, offline rebuild, watches, and the timer. [Installation](docs/installation.md) covers the native installers.

![Current ModelPrepper command help](docs/assets/cli-help.png)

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
