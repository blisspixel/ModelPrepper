# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep the models you care about on disks you control.**

ModelPrepper is a native Rust utility being built for personal preservation of open-weight AI models. Its goal is complete, verified copies that remain inspectable when a publisher disappears, a host changes its terms, or access is restricted.

Local custody, portable data, and user control are central. The project rejects censorship and authoritarian concentration of AI access. Read the [project principles](intent.md) and [user experience plan](docs/user-experience.md).

## Project status

**Experimental prototype.** The job that works today is a verified copy of one model on a disk you control, plus a second verified copy you can inspect and rebuild from after the publisher is gone.

Start with a model folder you already have: save a pinned source review, adopt the matching files, verify a replica on another volume, and rebuild from that backup bundle with the hub unreachable. The [validation drills](docs/validation-drills.md) explain what to check before relying on a restored copy.

| Workflow | Commands available now |
| --- | --- |
| Vault and disks | `config init/check`, `init`, `status`, `catalog-backup`, `update` |
| Source review | `resolve`, `propose`, `proposals list/show`, `decide` (rejection only; approval stays blocked) |
| Local custody and recovery | `verify-local`, `adopt`, `import`, `fetch`, `replica`, `verify-sealed`, `rebuild`, `local list` |
| Planning and preflight | `plan` (`publisher-safetensors-v1`, `selected-gguf-v1`), `budget`, `kit`, `readiness` |
| Automation and lists | `watch`, `schedule preview/install/remove`, `collection *`, `discover` |

Current boundaries:

- **Transfer approval and workspace accounting:** `decide --decision approve` stays blocked, `transfer_authorized` stays `false`, and `workspace_bytes` stays `null` until workspace bounds, response-body accounting, and approval gates qualify.
- **Catalog and seal safety:** Opening a catalog from schema 1 through 7 upgrades it transactionally to schema 8 without rewriting volume files. `watch` records a dated upstream event when the publisher reports a watched repository or revision missing, private, or gated, and `status` shows the local copies it protects; nothing is deleted. `fetch` writes `modelprepper-bundle.json` beside the sealed files; a renamed directory without that bundle is not a seal. Symlinks and Windows reparse points are not followed. Network catalogs, FAT/exFAT, unknown filesystems, and read-only mounts are refused before writes.
- **No ranking, hub search, or retirement:** `discover` searches only the embedded source catalog; `collection` stores and inspects operator-written lists without resolving, ranking, downloading, or retiring copies.
- **Release status:** Clean-machine setup, the ten-minute planning drill, published checksums/provenance, live network-share/HDD measurements, and per-OS recovery drills remain open. There is no stable production release yet. See [implementation status](docs/implementation-status.md) for observed evidence and the [roadmap](docs/roadmap.md) for the order of work.

Optional extras (not installed with the CLI):

- **Omarchy bar chip:** [plugins/omarchy-presence](plugins/omarchy-presence/README.md) projects `status` into disk presence only.
- **Headless Linux runbook:** [docs/headless-linux.md](docs/headless-linux.md) covers supervised external intake, prepared systemd service units, and optional container packaging for an always-on host with a separate data drive.

## Get started

Build from source with the pinned Rust toolchain:

    git clone https://github.com/blisspixel/ModelPrepper.git
    cd ModelPrepper
    cargo build --locked --release

Rust is required to build. The resulting executable needs no Rust, Python, Node, Docker, database installation, inference server, or GPU to run. Platform qualification is tracked in CI and the release plan; production binary releases are not available yet.

PowerShell and shell installers are prepared for verified native releases and offline archives. Installed release binaries can also run `modelprepper update --check` or `modelprepper update` to verify and install a published release on demand, while source checkouts print Cargo rebuild guidance. A Windows preview tag is not a production release and is not what `latest` installs. See [installation](docs/installation.md) for the limits.

Create a configuration and initialize an empty vault:

    cargo run --locked --release -- config init --output config.local.toml --catalog catalog --volume models
    cargo run --locked --release -- config check --config config.local.toml
    cargo run --locked --release -- init --config config.local.toml
    cargo run --locked --release -- status --config config.local.toml

Relative storage paths resolve against the config file. Setup refuses unrelated files, overlapping directories, symlinks, and Windows reparse points. Repeating init retains disk identities. A missing or substituted disk is reported without being adopted.

Inspect a public model without downloading weights:

    cargo run --locked --release -- resolve --repo Qwen/Qwen2.5-0.5B-Instruct --revision main

Review the resolved 40-character commit and license evidence (a license tag alone is insufficient; a `NOTICE` beside matching license text reports `notice_present`). Output adapts automatically: terminals get concise text with a `next:` step, while pipes and `--json` emit compact JSON (`--pretty` indents JSON; `--color auto|always|never` and `NO_COLOR`/`TERM=dumb` control text color only). See [contracts](docs/contracts.md#cli-output-and-errors) for full exit-code and formatting rules.

If you already have the model files locally, save the review for that exact commit and verify and adopt the folder offline (`upstream-verified (local source)` provenance; absent optional files are excluded while damaged optional files fail):

    cargo run --locked --release -- propose --config config.local.toml --repo Qwen/Qwen2.5-0.5B-Instruct --revision <commit>
    cargo run --locked --release -- verify-local --config config.local.toml --plan <plan_id> --path ~/Downloads/qwen
    cargo run --locked --release -- adopt --config config.local.toml --plan <plan_id> --path ~/Downloads/qwen --copy

`verify-local --config ... --plan <plan_id>` stays completely offline; `verify-local --repo` resolves from the publisher. To inspect Ollama manifests without touching blobs or calling the Ollama API, run `local list [--config config.local.toml]`. Use `import` for local folders that have no upstream proof (`local-baseline`), and `replica` / `verify-sealed` / `rebuild` for second-volume backups and offline catalog reconstruction. See [getting started](docs/getting-started.md) for walkthroughs of every workflow.

Try the offline planning fixture:

    cargo run --locked --release -- plan --config examples/config.toml --inventory tests/fixtures/inventory.json --available-bytes 500000000000

The synthetic fixture produces a 5,504-byte preview. Local metadata never authorizes a transfer. See [getting started](docs/getting-started.md) for paths, output, and common problems.

## Current CLI captures

These images render actual output captured from the current release executable. They show the prototype CLI, not a proposed dashboard. Source fingerprints and image checksums are validated by CI; [capture instructions](docs/screenshots.md) explain regeneration.

![Current ModelPrepper command help](docs/assets/cli-help.png)

![Current offline vault status output](docs/assets/cli-status.png)

## Designed for independent custody

- One native implementation with no required hosted ModelPrepper account or telemetry.
- Explicit selection and budgets, with explainable plans and approval boundaries.
- Ordinary self-contained folders and documented manifests.
- Verified resumption, older revision retention, cold storage, reconstruction, and replicas.
- Separate evidence for byte integrity, provenance, and actual offline loading.

These are product requirements. [Current status](docs/implementation-status.md) distinguishes implemented behavior from planned work.

## Cryptographic integrity and post-quantum readiness

- **At-rest archival hashes:** Every newly sealed bundle (`modelprepper-bundle.json`) records both `SHA-256` and `SHA-512` (FIPS 180-4) in a single streaming pass. `SHA-256` preserves compatibility with Hugging Face LFS and existing tooling; `SHA-512` provides the CNSA 2.0 512-bit hash strength margin for long-term offline archives. Legacy bundles with `SHA-256` alone remain readable, and `rebuild` checks `SHA-512` whenever recorded. `git_sha1` is used only to match upstream Git blob identities on public repositories and is never used as a local custody seal digest.
- **Release checksums and provenance:** Release packaging generates both `SHA256SUMS` and `SHA512SUMS` alongside GitHub build-provenance attestations. Offline archive checksum verification relies only on hash functions and uses no public-key cryptography. `modelprepper update` verifies `SHA256SUMS` and, when published, `SHA512SUMS`.
- **Transport and signature boundaries:** Public Hugging Face and GitHub HTTPS requests use `ureq` with `rustls` (`ring` provider) and send no credentials or private user data; downloaded bytes are authenticated against pinned hashes rather than relying on transport confidentiality. Hybrid post-quantum TLS key exchange (`X25519MLKEM768`, FIPS 203) is not enabled in the current `ring` provider and is tracked for when a clean cross-target Rust provider satisfies [stack and dependency policy](docs/stack.md) and static-CRT build gates. Post-quantum signatures (FIPS 204 `ML-DSA` and FIPS 205 `SLH-DSA`) for release provenance and optional signed collections remain tracked for Sigstore and Rust ecosystem readiness.

## Documentation

| Start here | Engineering and operation |
| --- | --- |
| [Getting started](docs/getting-started.md) | [Contracts and reason codes](docs/contracts.md) |
| [Native installation](docs/installation.md) | [Durable source reviews](docs/source-reviews.md) |
| [Current status](docs/implementation-status.md) | [Architecture](docs/architecture.md) |
| [Product plan](docs/product.md) | [Storage and recovery](docs/storage.md) |
| [User experience and quality of life](docs/user-experience.md) | [Preservation and offline readiness](docs/preservation.md) |
| [Personal archival policies](docs/archive-policy.md) | [Dependency-aware selection](docs/worries.md) |
| [Roadmap](docs/roadmap.md) | [Native transfer investigation](docs/transfer-spike.md) |
| [Project principles](intent.md) | [Dependencies and platform policy](docs/stack.md) |
| [Responsibilities and limits](docs/notice.md) | [Quality and CI gates](docs/quality.md) |
| [Contributing](CONTRIBUTING.md) | [Repository and release gates](docs/release.md) |

Additional design details: [durable staging experiment](docs/staging-journal.md), [staged transfer recovery](docs/staged-recovery.md), [model sources and mirrors](docs/model-sources.md), [interfaces](docs/interfaces.md), [validation drills](docs/validation-drills.md), and [related projects](docs/related-projects.md).

## License and disclaimer

Project code and documentation are [MIT licensed](LICENSE). Preserved models and third-party artifacts retain their own licenses and restrictions.

The software is provided as is, without warranty. The authors and copyright holders disclaim warranties and liability to the extent stated in the MIT license and permitted by applicable law. No guarantee is made about security, data retention, continued source access, model safety, legality, or fitness for a particular purpose.

You are responsible for authorized access, upstream rights, applicable laws, safe execution, and independent backups. A checksum does not establish that a model is safe or runnable. Project philosophy and automated license matching are not legal advice. Read the [full responsibilities and limits](docs/notice.md) before relying on the utility.
