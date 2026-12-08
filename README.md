# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep the models you care about on disks you control.**

ModelPrepper is a native Rust utility being built for personal preservation of open-weight AI models. Its goal is complete, verified copies that remain inspectable when a publisher disappears, a host changes its terms, or access is restricted.

Local custody, portable data, and user control are central. The project rejects censorship and authoritarian concentration of AI access. Read the [project principles](intent.md) and [user experience plan](docs/user-experience.md).

## Project status

**Experimental prototype.** The job that works is a verified copy of one model on a disk you control, and a second copy you can check after the publisher is gone.

Start with a model folder you already have. Save a pinned source review, adopt the
matching files, then verify a replica on another volume. If the original catalog
is lost, rebuild from the backup bundle with the publisher unreachable. The
[recovery drill](docs/validation-drills.md) explains what to verify before
relying on the restored copy.

What you can do now:

- `config`, `init`, and `status` create a vault and show disk identity, the filesystem, and free space.
- `resolve`, `propose`, `proposals`, and `decide` pin a public commit and record a review. Approval is blocked.
- `verify-local` and `adopt` check a folder you already have and store the matched files. `import` records a folder with no upstream proof and does not relabel it.
- `fetch` seals one granted revision. `replica` copies that revision or a verified local adoption onto another volume. `rebuild` reconstructs the catalog from those bundles with the hub unreachable.
- `plan`, `budget`, and `kit` preview a selection. They do not reserve space. `workspace_bytes` stays null.
- `watch` runs each configured watch once and fetches only inside a current grant and the weekly byte ceiling. `schedule` installs that weekly timer only when the preview digest matches. CI does not enable a live timer.
- `collection` stores a list you wrote. `select` keeps entries by exact text. It does not rank, resolve, or download. `discover` searches only the embedded source catalog.
- `collection custody` names the sealed plans, their volumes and sizes, and why they are not retired. It does not retire a copy.
- `verify-sealed` hashes the custody copy of one plan. Add `--volume <label>` to check a recorded backup even with the primary offline. Find the plan ID in `status --json`. A directory symlink is not followed. Other plans are not read.

Opening a catalog written at schema 1 through 6 moves it to schema 7 and keeps the rows that schema stored. Schema 0 and schema 8 are refused. A file on the volume is not rewritten.

Still open: clean-machine setup, the ten-minute planning drill, published checksums and provenance, and a recovery drill on each OS. There is no stable release. The tool does not search the hub for models, rank them, or drop a copy.

| Available now | Behavior |
| --- | --- |
| config init/check | Create configuration exclusively and validate its schema, policies, and non-overlapping paths. |
| init | Initialize bundled SQLite and adopt empty storage directories with stable disk identities. |
| status | Inspect catalog, disk identities, the filesystem type, preserved copies, and actual free space without publisher access. |
| update | Check GitHub Releases or install a verified native release archive only when invoked by the user. Source checkouts print Cargo rebuild guidance. |
| resolve | Pin a public commit and verify license, configuration, tokenizer configuration, and index evidence. GGUF-only repos are labeled `gguf-v1`. |
| propose / proposals / decide | Save exact source reviews, browse offline, and record rejection. Approval remains blocked. |
| verify-local / adopt | Compare a local folder with a resolved commit, then copy or move the matched file set. Absent optional files are excluded. |
| local list | Read Ollama manifests and say whether each tag was checked against the catalog. Nothing in the store is changed. |
| plan | Preview untrusted local inventory with selected files, costs, exclusions, and blockers. `selected-gguf-v1` names GGUF files with `--select`. |
| budget | Compare pinned candidate sizes with the storage ceiling. Nothing is reserved or transferred. |
| kit | Report a person-written slot list from saved evidence. Empty slots stay empty. One model counts once in the physical total. |
| readiness | Read a local runtime recipe and report capability closure, rights, disk presence, and recorded readiness. Use `--runtime-root` for a separately retained runtime and `--evidence-log` for a retained drill log. |
| fetch | Seal one granted revision. New payload requests share the weekly budget with watch. Approval stays blocked. |
| catalog-backup | Save a private, consistent SQLite snapshot and its SHA-256. Retain config and payload separately. |
| replica | Copy a sealed revision or verified local adoption onto another volume after a full hash. The backup retains the original provenance. No network. The failure domain stays unlabeled. A directory symlink is not followed. |
| rebuild | Reconstruct custody and replica rows from on-volume bundles. A missing catalog is rebuilt from volume markers. A partial scan lists outstanding copies and exits nonzero. Approvals are not copied. |
| import | Record a local folder as `local-baseline`. Matching bytes do not relabel it as upstream-verified. A directory symlink is not followed. |
| watch | Run each configured watch once. A new commit is a new plan. Older revisions stay. A fetch happens only inside a current grant and the UTC-week transfer ceiling. |
| schedule | Preview, install, or remove one weekly timer that runs `watch` once. Install requires the preview digest. The timer does not approve a transfer. |
| collection | Store a list you wrote, show what is sealed, and say why a copy is not retired. It does not rank, resolve, download, or retire. |

See [implementation status](docs/implementation-status.md) for observed evidence and the [roadmap](docs/roadmap.md) for the order of work. A GGUF selection carries its license and notice text. TLS and kernel socket buffers are measured, and a plan still leaves workspace bytes empty until that measurement covers every selected file. `fetch` writes `modelprepper-bundle.json` beside the files. A renamed directory without that file is not a seal. `status` names the filesystem. A network catalog, FAT or exFAT, an unknown type, and a read-only mount are refused before a write. A live network share was not mounted, and HDD timing was not measured.

An optional Omarchy bar chip lives in [plugins/omarchy-presence](plugins/omarchy-presence/README.md). It is not installed with the CLI and it is not a marketplace plugin. The chip reads `status` and reports disk presence only.

For an always-on guest with a separate data drive, follow the [headless Linux runbook](docs/headless-linux.md). It covers external intake, measured storage and recovery from independent media, plus a prepared system service profile and optional container packaging of the same CLI. Neither is installed automatically.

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

Review the resolved commit and original license evidence. A license tag alone is insufficient. A NOTICE file beside matching license text is `notice_present`: the notice is captured, it is not called a conflict, and it is not a match. Source inspection always reports transfer_authorized=false. A terminal prints a short text verdict and one next step. A pipe, or `--json`, prints compact JSON; `--pretty` indents that JSON. `--json` also wins over `local list --format text`. Color is `--color auto|always|never`, and `NO_COLOR` or `TERM=dumb` turns it off. JSON is never colored. A missing repository is `repository_not_found_or_private` (Hugging Face uses HTTP 401 for both), and a missing revision is `revision_not_found`.

On a terminal, a failure is one `error:` line and one `next:` line. Piped failures stay a JSON object with `error.code` and `error.message`. Argument errors exit 2. Application errors exit 1. A closed pipe exits 0.

If you already have the files, verify them against that commit and adopt the folder. This is not a download, and it is not a local-baseline import. Every required file must match the resolved sizes and upstream hashes, and the commit must already have matched license evidence. An optional file that is simply absent is an exclusion: it is not copied and it is not sealed in the manifest. An optional file that is present and matches is kept. A damaged optional file still fails the check. Verification, copy, manifest, retry, and move cleanup use that same frozen set. The catalog then records provenance `upstream-verified (local source)`. A successful adopt prints a preservation receipt. A failed or partial adopt does not.

Use the exact commit from inspection and the full `plan_id` returned by `propose`. The two subsequent commands use that saved review offline.

    cargo run --locked --release -- propose --config config.local.toml --repo Qwen/Qwen2.5-0.5B-Instruct --revision <commit> --json
    cargo run --locked --release -- verify-local --config config.local.toml --plan <plan_id> --path ~/Downloads/qwen
    cargo run --locked --release -- adopt --config config.local.toml --plan <plan_id> --path ~/Downloads/qwen --copy

`verify-local --repo` resolves that commit from the publisher. `verify-local --config config.local.toml --plan <plan_id> --path ...` uses the saved review and does not contact the network. On a terminal, hashing progress is one line rewritten in place. A pipe prints at most one line per ten percent of each file, and `--quiet` prints none. `local list` reads Ollama tags only. Without `--config` the coverage is `not_checked`. With `--config` it reports `none_recorded`, `partially_recorded`, or `all_components_recorded`, plus matched and total distinct digests and the missing roles. That match is historical byte identity from the catalog. It is not a fresh hash, not proof the disk is mounted, and not proof the model runs offline. Disconnecting a disk does not erase a recorded match. The command never calls the Ollama API and never modifies blobs.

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

Additional design details: [durable staging experiment](docs/staging-journal.md), [model sources and mirrors](docs/model-sources.md), [interfaces](docs/interfaces.md), [watch/discovery priorities](docs/worries.md), and [related projects](docs/related-projects.md).

## License and disclaimer

Project code and documentation are [MIT licensed](LICENSE). Preserved models and third-party artifacts retain their own licenses and restrictions.

The software is provided as is, without warranty. The authors and copyright holders disclaim warranties and liability to the extent stated in the MIT license and permitted by applicable law. No guarantee is made about security, data retention, continued source access, model safety, legality, or fitness for a particular purpose.

You are responsible for authorized access, upstream rights, applicable laws, safe execution, and independent backups. A checksum does not establish that a model is safe or runnable. Project philosophy and automated license matching are not legal advice. Read the [full responsibilities and limits](docs/notice.md) before relying on the utility.
