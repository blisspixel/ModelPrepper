# ModelPrepper

[![CI](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/blisspixel/ModelPrepper/actions/workflows/ci.yml)

**Keep the models you care about on disks you control.**

> In [1933](https://encyclopedia.ushmm.org/content/en/article/book-burning), Germany's new regime burned books to control what people could read and think. Today, the knowledge of millions of writers, scientists, and programmers is compressed into open AI models, and it can be gated, licensed away, or deleted far more quietly than a bonfire. ModelPrepper is a library for the age of AI: find, verify, and keep the models that carry human knowledge, so no one can burn them.

ModelPrepper is a native Rust utility being built for personal preservation of open-weight AI models. Its goal is complete, verified copies that remain inspectable when a publisher disappears, a host changes its terms, or access is restricted.

Local custody, portable data, and user control are central. The project rejects censorship and authoritarian concentration of AI access. Read the [project principles](intent.md) and [user experience plan](docs/user-experience.md).

## Why this exists

This project is opinionated. It is a tool for people anywhere who value freedom. It holds that publishing and possessing code, mathematics, and model weights is a form of free expression, and that people should be able to keep the tools they rely on without asking permission. Many free nations have written that conviction down: the [Universal Declaration of Human Rights](https://www.un.org/en/about-us/universal-declaration-of-human-rights) (Article 19) protects the freedom to "seek, receive and impart information and ideas through any media and regardless of frontiers," and the American First and Second Amendments protect speech and self-reliance because those in power have repeatedly tried to control both. Model weights are numbers. Keeping them should not require an account, a license, or someone watching.

History shows how quickly access to knowledge and tools can be cut off:

- **1933, Germany.** Nazi student groups publicly burned books by Jewish, liberal, and dissident authors as the regime moved to control what could be read ([United States Holocaust Memorial Museum](https://encyclopedia.ushmm.org/content/en/article/book-burning)).
- **1930s to 1960s, Soviet Union.** The state declared genetics politically incorrect, dismissed and imprisoned scientists, and set back Soviet biology for a generation ([Lysenkoism](https://en.wikipedia.org/wiki/Lysenkoism)). Banned writing survived only as hand-copied [samizdat](https://en.wikipedia.org/wiki/Samizdat).
- **1990s, United States.** Strong encryption was regulated as a munition. Publishing cryptographic source code required an export license until courts treated code as protected speech ([Bernstein v. United States](https://en.wikipedia.org/wiki/Bernstein_v._United_States)).
- **2000, United States.** Courts ordered websites to stop posting and even linking to a short program that decrypts DVDs, and a prime number encoding it became known as an illegal number ([DeCSS](https://en.wikipedia.org/wiki/DeCSS)).
- **2011 onward, many countries.** Governments, starting with Egypt during the 2011 protests, have switched off national internet access to silence dissent ([Internet shutdowns](https://en.wikipedia.org/wiki/Internet_shutdown)).
- **Ongoing, China.** The Great Firewall blocks foreign services, and generative AI services must register with the state and follow its content rules ([Great Firewall](https://en.wikipedia.org/wiki/Great_Firewall), [2023 rules](https://techcrunch.com/2023/07/13/china-unveils-provisional-rules-for-generative-ai-services)).
- **2018, Russia.** Regulators blocked the Telegram messenger after it refused to hand over encryption keys ([Blocking of Telegram in Russia](https://en.wikipedia.org/wiki/Blocking_of_Telegram_in_Russia)).
- **2020, United States.** A music industry group used a copyright notice to have GitHub remove youtube-dl, a widely used download tool, until it was restored after public pushback ([GitHub](https://github.blog/2020-11-16-standing-up-for-developers-youtube-dl-is-back/)).
- **2026.** Proposals in several jurisdictions would add identity checks, licensing, or release restrictions for open-weight models, and leading AI companies are divided on whether open weights should be restricted ([Axios](https://axios.com/2026/07/27/nvidia-anthropic-openai-open-weight-debate)).

**Where things are headed.** The pressure on open models is building from several directions at once. A bill introduced in the US Congress in December 2026 would require platforms to verify the identity of people who download certain open-weight models ([TRACE Act](https://dev.to/max_quimby/open-weight-with-a-government-id-3o8d)), and a separate draft would give officials power to restrict or delay some model releases ([SAFE AI Act draft](https://groundtruth.day/news/safe-ai-act-discussion-draft-frontier-oversight-2026-12-11.html)). Some of the largest AI companies have lobbied to restrict open weights, while others oppose it ([Axios](https://axios.com/2026/07/22/openai-anthropic-open-models-trump-china)). Hosting platforms already remove models under their own [content policies](https://huggingface.co/content-policy), sometimes without public explanation. None of these has become a ban, and some may never pass. The danger is the direction: access that once needed nothing becomes access that needs an account, then an identity check, then permission. Unlike a book, a frontier model cannot be rewritten from memory; training one costs millions and needs data and hardware few people have. Once the public copies are gone, the only ones left are the ones people kept.

**How it escalates.** Not every rule is a step toward tyranny, and many rules about technology are reasonable. But control rarely arrives all at once. It starts with something that sounds reasonable: we only want to know who is downloading. Then we only want a little telemetry. Then we only want to see what you ask, what you write, and who you talk to. Each step is small, and each makes the next one easier, because the records already exist. History shows where that road can end. Lists of who reads what become lists of who to watch, then lists of who to punish. Registries of who reads, believes, or says the wrong things have been used to take away people's jobs, savings, freedom, and sometimes their lives. In 1821 the poet Heinrich Heine warned, "Where they burn books, they will in the end burn people too." His words are set into the ground at the [Bebelplatz memorial](https://en.wikipedia.org/wiki/Bebelplatz) in Berlin, where the 1933 burning took place. It started with books. "Never again" is not only a promise about the last step; it is a promise to notice the first ones. Nothing proposed today is comparable to those crimes, and this project does not claim otherwise. These are warning signs, and warning signs are when to act. The safest record is the one that was never made. That is why ModelPrepper requires no account, sends no telemetry, and works entirely on disks you own.

Models also disappear for ordinary reasons: a publisher changes its mind or its license, a company closes, a host changes its rules, a mistake is made. ModelPrepper does not guess why a source went dark. It records that access changed and protects the copies you already have.

**Your responsibility.** Defending the freedom to keep knowledge is not a license to harm others, and this project exists for preservation, study, and private use, not for attacking anyone. This is a statement of the project's values, not legal advice. Laws differ by country and change over time. You are responsible for what you download, keep, run, and share, for honoring licenses, and for following the laws that apply to you. See [operating responsibilities](docs/notice.md).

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
