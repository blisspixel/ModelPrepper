# Roadmap

The latest published preview is [v0.28.0](https://github.com/blisspixel/ModelPrepper/releases/tag/v0.28.0). [Back up the catalog before upgrading](installation.md#before-upgrading). A bundle rebuild does not recover grants or all catalog history. See [implementation status](implementation-status.md) and [contracts](contracts.md) for command limits and [current delivery order](#current-delivery-order) for open work.

## Source changes after v0.28.0

These changes require newer source files than the published preview. Standalone discovery and comparison never approve a transfer. The separate `keep --apply` path authorizes transfers unless used with `--scan-to`.

| Task | Available in source | Evidence still needed |
| --- | --- | --- |
| Check a security research reference | [Optional offline record](offline-tools.md#optional-security-research-record) for an unsigned tag and license, available by explicit CLI topic only. | [#287](https://github.com/blisspixel/ModelPrepper/issues/287) tracks separate private archive evidence. A reference alone establishes no custody. |
| Archive selected kits | [Opt-in local encryption and external upload](optional-archive.md) with example AWS and Azure templates. | Local transport drill only. Provider deployment, retrieval and cost remain unqualified. |
| Keep preferred models | [Keep one source or follow explicit publisher filters](keep.md) with a separate metadata inbox, daily publisher rotation, optional pinned transfer slices and protection at publication. | Measure long-running coverage and test interrupted upgrades during hub outages. |
| Check local survival | [Compare recipes](survival.md), point out shared runtime dependencies and [size verified replica gaps](replica-budget.md). | Verify physical independence and run a disconnected restore drill on the target. |
| Check news coverage | [Review publication dates](news-check.md) and spot quiet or unavailable feeds. | Check original publisher evidence before treating a story as a change in access. |
| Inspect catalog state without upgrading | The [presence widget](../plugins/omarchy-presence/README.md) uses `status --inspect-only` for polling and inspection. | Exercise the panel and shell lifecycle with owner approval in [#19](https://github.com/blisspixel/ModelPrepper/issues/19). |
| Estimate replica costs from a client | [MCP](interfaces.md#mcp) exposes `vault_replica_budget` with an optional byte allowance for a subset affected by open publisher alerts. Clients can also use [stateless discovery](agent-skills.md#choose-the-request-format). | Validate host integration in [#151](https://github.com/blisspixel/ModelPrepper/issues/151). A budget grants no permission to copy or retire files. |
| Preserve an existing install on replacement errors | Both installers and the built-in CLI updater check the staged version before publishing and attempt license recovery on executable replacement failure. | Qualify upgrades and recovery on clean systems in [#112](https://github.com/blisspixel/ModelPrepper/issues/112). |
| Keep Linux desktop accessibility available | The [AT-SPI bridge](desktop.md#run-from-a-checkout) uses patched D-Bus dependencies. CI queries the running app for setup controls. | Test with a screen reader. Revisit the compatibility crate when [AccessKit publishes its updated adapter](https://github.com/AccessKit/accesskit/issues/927), tracked in [#177](https://github.com/blisspixel/ModelPrepper/issues/177). |
| Verify a CLI release before extraction | The [installer's optional online source check](installation.md#verify-release-provenance-before-extraction) verifies the archive against the release workflow, tag and independently reviewed commit. | Exercise clean installs and rollback on each target. Keep trusted checksums for disconnected installs. |
| Notice a new or edited repository | [Chronological snapshots](contracts.md#compare-discovery-snapshots) compare commits and access flags. [Refresh](contracts.md#refresh-publisher-scans) previews up to 64 named author scans offline. Only `--check` repeats the queries online. | Retain the baseline and each subsequent run for comparison. |
| Investigate a repository that disappeared from a scan | [Discovery history](contracts.md#discovery-history) traces gaps, returns and changes across up to 32 saved runs offline. It counts complete scans separately in the latest gap. | Check publisher access separately. Even repeated gaps cannot establish removal. |
| Monitor the latest run | [Monitored refresh](contracts.md#monitor-a-refresh-in-one-pass) saves combined events for two runs in one pass. [Discovery monitor](contracts.md#discovery-monitor) replays longer histories offline and can flag new access restrictions or changes to recorded repositories. | Supply a new destination per run. No background polling or automatic retry. |
| Check what the vault already records | The [offline inbox](contracts.md#discovery-inbox) matches repository names and commits to reviews and recorded originals. Focus on known repositories with `--known-repos`. Use `--reviewable` to exclude ambiguous, restricted or already recorded pins. | Check each plan's selected files, policy and provenance. Inspect copy health separately. |
| Check one GGUF variant | [Compare the saved and current inventories](contracts.md#check-the-gguf-variant-you-kept) with `--select` to include split siblings. Root legal and terms files are captured as policy evidence on new resolutions. | Review all terms and compare the physical files against their recorded digests. |
| Investigate changed or relocated files | [Compare pinned inventories](contracts.md#compare-pinned-inventories) for terms, path and identity changes. [Locate weights](contracts.md#locate-weights-across-saved-inventories) across saved candidates by SHA-256 and size, checking projectors separately. | Save complete resolution reports while sources are accessible. A matching digest claim still needs access, rights, complete file selection and byte checks. |
| Find candidates for several missing sources | [Compare coverage](recovery-candidates.md) for weights and projectors together, distinguishing a single matching pin from files spread over multiple pins. | Check license changes, file access and actual bytes. Test the complete model offline. |
| Review a possible replacement | [Recovery evidence](recovery-evidence.md) checks saved file observations against an exact candidate pin and flags license evidence changes. | Confirm current access, permission and actual file bytes. |
| Choose optional backups | One verified local original is the default. [Replica budget](replica-budget.md) can suggest a subset within spare capacity for repositories with unresolved access alerts. | If choosing a backup, confirm independent storage, reserve capacity for overhead and complete a restore drill. |

## Delivered in v0.28.0

1. Dual SHA-256 and SHA-512 installer verification ([#112](https://github.com/blisspixel/ModelPrepper/issues/112)): `install.sh` (`--sha512`) and `install.ps1` (`-Sha512`) verify optional offline SHA-512 digests and automatically fetch and strictly verify `SHA512SUMS` on online installs when published (14 installer checks in that release).
2. Complete `[retention]` config parity ([#140](https://github.com/blisspixel/ModelPrepper/issues/140)): `tui` now loads `RetentionPolicy::default_for(config)` and preserves toggled modes across refreshes in both directions, aligning CLI, MCP, Desktop, and TUI (automatic deletion remains disabled).
3. Starter rush-order and separate evidence fields ([#136](https://github.com/blisspixel/ModelPrepper/issues/136)): `add --starter` and Desktop starter cards report `rush_stage` (`first_minutes` / `first_hours`), `custody_status` (`vault_not_checked`, `not_in_vault`, `recorded_in_vault`), and `offline_task: "untested"` independently of fit estimates.
4. Recorded `v0.27.0` Linux qualification drills ([#260](https://github.com/blisspixel/ModelPrepper/issues/260), [#151](https://github.com/blisspixel/ModelPrepper/issues/151), [#140](https://github.com/blisspixel/ModelPrepper/issues/140), [#112](https://github.com/blisspixel/ModelPrepper/issues/112), [#137](https://github.com/blisspixel/ModelPrepper/issues/137)) in [validation drills](validation-drills.md#december-26-2026-v0270-linux-qualification-drills).

## What's next and why

Choose work by the outcome it changes. The delivery waves below record sequencing for release qualification. Development can proceed independently wherever the relevant safety checks hold.

| Work that can proceed now | What still needs evidence |
| --- | --- |
| Qualify optional offline tool sets ([#287](https://github.com/blisspixel/ModelPrepper/issues/287), [#288](https://github.com/blisspixel/ModelPrepper/issues/288)) | Distinguish a reference, a verified archive and a successful offline task. The compiler drill needs an approved budget, provenance review and an isolated authorized host. Record native and browser outcomes separately. |
| Improve discovery, source recovery and retention previews ([#134](https://github.com/blisspixel/ModelPrepper/issues/134), [#140](https://github.com/blisspixel/ModelPrepper/issues/140)) | Compare candidates against retained evidence. Keep removal disabled until independent recovery, a live upstream recheck, reversible removal and owner approval are in place. |
| Improve onboarding and desktop usability ([#136](https://github.com/blisspixel/ModelPrepper/issues/136), [#224](https://github.com/blisspixel/ModelPrepper/issues/224)) | Check keyboard navigation, screen readers, narrow windows, scaling and clean installs on Linux, Windows and macOS. Desktop 1.0 tracks these once, including the remaining manual checks from the [original design](https://github.com/blisspixel/ModelPrepper/issues/150). |
| Improve updates, storage and recovery ([#112](https://github.com/blisspixel/ModelPrepper/issues/112), [#107](https://github.com/blisspixel/ModelPrepper/issues/107), [#80](https://github.com/blisspixel/ModelPrepper/issues/80)) | Verify updater provenance, test power loss and absent disks, and measure workspace use before setting a bound. Exercise independent media on each target. |
| Test optional integrations ([#151](https://github.com/blisspixel/ModelPrepper/issues/151), [#19](https://github.com/blisspixel/ModelPrepper/issues/19)) | Check host permissions and shell interactions in authorized sessions. These integrations are optional for CLI releases. |
| Review dependency exceptions ([#148](https://github.com/blisspixel/ModelPrepper/issues/148), [#177](https://github.com/blisspixel/ModelPrepper/issues/177)) | Recheck the two dependency graphs by March 12, 2027. Remove exceptions as upstream versions converge. |

### Completed work and its limits

- [Readiness and recipes](https://github.com/blisspixel/ModelPrepper/issues/29) have a [documented cross-host Linux task and missing-runtime drill](validation-drills.md). The result applies to that task and runtime.
- [Network privacy](https://github.com/blisspixel/ModelPrepper/issues/137) covers the native client's [proxy selection and refusal behavior](contracts.md), [local traces](storage.md#local-traces-disk-encryption-and-wiping) and [operator responsibilities](notice.md). A configured route cannot prove anonymity. Recheck privacy before adding any external sharing client.
- [Versioned owner signatures](https://github.com/blisspixel/ModelPrepper/issues/260) support [renewal and independent trust anchors](post-quantum-signing.md). An [offline recovery test](../tests/signing_recovery.rs) uses disposable keys. Each owner decides whether and when to rotate real keys.

## Delivered in v0.27.0

1. Versioned post-quantum owner signing and verification hardening ([#260](https://github.com/blisspixel/ModelPrepper/issues/260)): `ml-dsa-65` (FIPS 204) and `hybrid-ed25519-ml-dsa-65` keys, v3 bundle sidecars with non-destructive `sign bundle --renew` chains and prefix-continuity verification, v2 drill receipt signatures with `prior_signatures` and half-signed/`signer_key_id` refusal, full 3904-hex ML-DSA-65 `--public-key` pinning, and offline trust-anchor policy enforcement via `aws-lc-rs 1.20.0` (non-FIPS mode; see [post-quantum signing](post-quantum-signing.md)).
2. Hardened runner hand-off and MCP parity ([#151](https://github.com/blisspixel/ModelPrepper/issues/151)): Ollama commands use `mktemp` instead of a fixed `/tmp/Modelfile`, subfolder split GGUFs preserve relative shard paths with warnings, control characters in paths are refused, `mcp --print-config` strictly POSIX-quotes shell metacharacters, and `vault_runner_handoff` brings read-only MCP to 12 tools.
3. CLI/Desktop retention parity and Desktop workflow parity ([#140](https://github.com/blisspixel/ModelPrepper/issues/140), [#134](https://github.com/blisspixel/ModelPrepper/issues/134), [#151](https://github.com/blisspixel/ModelPrepper/issues/151), [#224](https://github.com/blisspixel/ModelPrepper/issues/224), [#260](https://github.com/blisspixel/ModelPrepper/issues/260)): `retention-preview` in CLI and Desktop honors persisted `[retention]` defaults (automatic deletion stays disabled), and Desktop adds **Run offline** runner hand-off, **Optional owner signature check**, multi-locator `--index` verification, plain-English PQ signing error advice, and updated companion CLI commands.

## Delivered in v0.26.0

1. Persistent `[retention]` configuration, `settings set retention|keep-revisions|stash-cap`, and `settings preset prepared` ([#140](https://github.com/blisspixel/ModelPrepper/issues/140)): non-policy settings honored by `retention-preview` while keeping automatic deletion disabled.
2. Read-only `modelprepper runner` hand-off generator (`llama-cpp`, `ollama`, `lm-studio`, `jan`, `vllm`) and `modelprepper mcp --print-config` ([#151](https://github.com/blisspixel/ModelPrepper/issues/151)): quoted commands and move/duplication warnings without executing runners or editing external harness configs, plus plugin manifest sync to `0.26.0`.
3. Multi-locator recovery index and false-redundancy detection (`verify-locator --index`, [#134](https://github.com/blisspixel/ModelPrepper/issues/134)): groups complete digest matches by `upstream_origin` (or normalized scheme+host) and flags shared single points of failure.
4. Offline Linux GPU VRAM detection and archive-first summary in `add --starter` ([#136](https://github.com/blisspixel/ModelPrepper/issues/136)), plus [local traces, disk encryption, and wiping](storage.md#local-traces-disk-encryption-and-wiping) documentation ([#137](https://github.com/blisspixel/ModelPrepper/issues/137)).

## Delivered in v0.25.0

1. Owner Ed25519 signing, OMS envelope inspection, and `verify-local` template linting ([#241](https://github.com/blisspixel/ModelPrepper/issues/241)): added direct `aws-lc-rs` (zero new transitive crates) for `sign keygen`, `sign bundle`, `sign verify`, and `sign drill`; added bounded offline `sign inspect-oms` and [oms-evaluation.md](oms-evaluation.md); wired static Jinja2/bidi linting into `verify-local`.
2. Zero-copy runtime views and signed drill receipts ([#239](https://github.com/blisspixel/ModelPrepper/issues/239)): added `view-export` (read-only CoW-friendly `std::io::copy` view outside vault volumes, `modelprepper-view.json`) and Ed25519 signatures on `DrillObservation` verified in `readiness` (marking invalid signatures `stale`).
3. Authenticated encrypted catalog snapshots and capability packs ([#244](https://github.com/blisspixel/ModelPrepper/issues/244)): added `MPENC001` (`PBKDF2-HMAC-SHA256` + `ChaCha20-Poly1305` with header AAD) for `catalog-backup --encrypt` and `catalog-restore` using `--passphrase-file` or `--passphrase-env`, plus `add --packs` and Desktop matched hardware-tier summary.
4. CoW `adopt` deduplication and physical allocation in retention previews ([#240](https://github.com/blisspixel/ModelPrepper/issues/240)): `adopt` uses `std::io::copy` with optional `--dedup` reuse from verified same-volume custody donors; `retention-preview` reports optional Unix `allocated_total_bytes`.
5. Pinned GitHub Releases runtime adapter and OCI ModelPack spike ([#243](https://github.com/blisspixel/ModelPrepper/issues/243)): added `runtime-release preview` and `inspect` (offline snapshot or single live tag query over configured proxy, never downloading/executing assets) and [oci-modelpack-spike.md](oci-modelpack-spike.md).
6. Ergonomics: `scrub --oldest-first` accepts bare flag or explicit boolean value.

## Delivered in v0.24.0

1. Single-drive self-healing parity sidecars ([#238](https://github.com/blisspixel/ModelPrepper/issues/238)): pure-Rust GF(2^8) Cauchy Reed-Solomon sidecars (`.modelprepper-parity.bin`) via `parity create`, `parity verify`, and `parity repair` without changing `modelprepper-bundle.json`, zero `unsafe`, and full-file SHA-256/SHA-512 re-verification after repair.
2. Offline air-gapped BagIt verification and import ([#242](https://github.com/blisspixel/ModelPrepper/issues/242)): `verify-bagit` validates RFC 8493 tag and payload SHA-256/SHA-512 manifests, symlinks, stray files, and `Payload-Oxum`; `import-bagit` verifies first and imports strictly as `local-baseline`.
3. Kernel `copy_file_range` / CoW-friendly publication and parallel multi-file hashing ([#249](https://github.com/blisspixel/ModelPrepper/issues/249)): `copy_verified` uses `std::io::copy` so Linux kernels apply `copy_file_range` / CoW reflinks automatically while preserving independent stage inodes across retries, and bounded `std::thread::scope` multi-file hashing speeds `verify_copy_dir` and `verify_and_manifest_selected`.
4. Error contract and CI enforcement ([#250](https://github.com/blisspixel/ModelPrepper/issues/250)): JSON CLI errors include `retry` and `next` guidance alongside `code`, `message`, and optional `retry_after_seconds`; `cargo xtask check-errors` enforces [error-codes.md](error-codes.md) in CI.
5. Deep GGUF template linting and digest-bound readiness ([#241](https://github.com/blisspixel/ModelPrepper/issues/241), [#239](https://github.com/blisspixel/ModelPrepper/issues/239)): `inspect-gguf` lints embedded `tokenizer.chat_template` and sibling Jinja/tokenizer files; `selected-gguf-v1` preflight validates GGUF structure, flags unsafe embedded templates, and detects stale drills on `runtime_sha256` or `template_sha256` drift.
6. Capability clusters, unified Desktop health, physical allocation, and Xet spike ([#243](https://github.com/blisspixel/ModelPrepper/issues/243), [#244](https://github.com/blisspixel/ModelPrepper/issues/244), [#240](https://github.com/blisspixel/ModelPrepper/issues/240)): added read-only `cluster` and MCP `vault_cluster` (11 read-only MCP tools), unified `unverified_copies` and `damaged_copies` in `Overview` and Desktop Library (and updated schema 12 warning), added Unix `allocated_bytes` reporting on `verify-sealed`, and published [xet-dedup-spike.md](xet-dedup-spike.md).

## Delivered in v0.23.0

1. Unattended transfer reliability and retry semantics ([#250](https://github.com/blisspixel/ModelPrepper/issues/250)): classify HTTP `429` (`source_rate_limited`), `408`/`500`/`502`/`503`/`504` (`source_server_error`), and ranged `400`/`416` (`range_rejected`) before content-encoding checks; parse IETF `RateLimit` (`t=`) and `Retry-After` delays (capped and bounded by `download_window_utc`); retry bounded `writer_busy` on payload measurements; never record rate limits or 5xx responses as go-dark events; publish `retry` classes and optional `retry_after_seconds` on MCP tool errors.
2. Immutable Hub repository identity and catalog schema 12 ([#251](https://github.com/blisspixel/ModelPrepper/issues/251)): capture and validate `_id`, `createdAt`, and `hashAlgorithm` (`unsupported_object_format` for non-`sha1` repositories), store `source_identities` outside plan ids and bundles, record `repository_replaced` events without clearing prior alerts or deleting copies, detect renames by `_id`, and add `verification_history`.
3. Fewer disk passes and verified custody seeding ([#249](https://github.com/blisspixel/ModelPrepper/issues/249), [#248](https://github.com/blisspixel/ModelPrepper/issues/248)): merge `finish_catalog` and `recover` reads into single-pass `verify_and_manifest_selected`, and seed unstaged files matching verified local custody SHA-256 and size before reserving weekly transfer bytes (falling back to HTTPS on any mismatch; new seals remain self-contained).
4. Cold-storage scrubbing, deterministic repair, and static supply-chain auditing ([#238](https://github.com/blisspixel/ModelPrepper/issues/238), [#241](https://github.com/blisspixel/ModelPrepper/issues/241)): add `scrub [--max-bytes] [--oldest-first]` and `repair --plan [--from-replica | --to-replica]` (preserving damaged files on mismatch and verifying donor digests first), plus `inspect-safetensors` (header bounds, dtype/offset checks, overlap and trailing-byte checks) and a non-executing Jinja2 chat-template and bidi-control linter.
5. GGUF readiness, RFC 8493 BagIt interchange, and calm vault health ([#239](https://github.com/blisspixel/ModelPrepper/issues/239), [#242](https://github.com/blisspixel/ModelPrepper/issues/242), [#244](https://github.com/blisspixel/ModelPrepper/issues/244)): accept `selected-gguf-v1` in `readiness`, add `export-bagit` and read-only `vault-diff`, and surface `originals_without_backup`, `unverified_copies`, and `damaged_copies` in `brief` and `tui` Overview.
6. Updated lockfiles (`libc 0.2.192`, `rustix 1.1.7`, superseding PR [#252](https://github.com/blisspixel/ModelPrepper/pull/252)) and added a VM qualification runbook to [validation drills](validation-drills.md#vm-qualification-runbook-waves-77-and-78).

Remaining open work stays honest: Wave 80 automatic removal ([#140](https://github.com/blisspixel/ModelPrepper/issues/140), gated on Wave 60), clean-machine multi-OS plus independent-media and physical-unplug drills ([#19](https://github.com/blisspixel/ModelPrepper/issues/19), [#29](https://github.com/blisspixel/ModelPrepper/issues/29), [#80](https://github.com/blisspixel/ModelPrepper/issues/80), [#107](https://github.com/blisspixel/ModelPrepper/issues/107), [#112](https://github.com/blisspixel/ModelPrepper/issues/112), [#150](https://github.com/blisspixel/ModelPrepper/issues/150), [#151](https://github.com/blisspixel/ModelPrepper/issues/151), [#224](https://github.com/blisspixel/ModelPrepper/issues/224)), and dependency holds ([#148](https://github.com/blisspixel/ModelPrepper/issues/148), [#177](https://github.com/blisspixel/ModelPrepper/issues/177)). Issues [#238](https://github.com/blisspixel/ModelPrepper/issues/238) through [#244](https://github.com/blisspixel/ModelPrepper/issues/244) closed across `v0.24.0` and `v0.25.0`.

## Delivered in v0.22.0

1. Enforced a `glibc 2.39` ceiling on Linux release and CI builds (`ubuntu-24.04` and `ubuntu-24.04-arm`) with an automated `cargo xtask check-elf --max-glibc 2.39` ABI check so portable Linux CLI and desktop archives run cleanly on Debian 13, Ubuntu 24.04 LTS, Ubuntu 26.04 LTS, and newer hosts (fixing `v0.21.0`'s `GLIBC_2.43` mismatch).
2. Hardened storage, catalog persistence, and crash-safety paths across catalog initialization, atomic snapshot staging, transaction-before-sidecar protection, case-insensitive selection bundle discovery, path-segment checks, and retention accounting.
3. Hardened streaming JSON parsing, discovery/feed/locator symlink checks, GGUF header bounds, MCP request validation, host scheduler XML/unit status checks, TOML settings editing, installer script redirect/StrictMode guards, and Proxmox/Linux deploy helpers.
4. Improved desktop keyboard navigation and accessibility ([#220](https://github.com/blisspixel/ModelPrepper/issues/220)): popup-safe Escape handling, strict modifier matching on `Ctrl/Cmd+1-5` and `R`, immediate scroll-to-focus in the main scroll view, preserved close-wait and update-channel state across actions, expanded `error_advice` guidance with colon-prose protection, AccessKit labels on repeated buttons and dropdowns, and clean 360 px wrapping.

## Delivered in v0.21.0

Settings shows the desktop preview version on a narrow window. **Check for updates** contacts GitHub Releases only after you press it. The preview channel selects the newest prerelease among the 20 most recent releases. The stable channel still reads the latest stable release and refuses a prerelease. After SHA-256 and SHA-512 match, the verified desktop archive is saved in a folder you choose. The running program stays in place. Close the app, extract the archive, and back up the catalog before you switch. Opening the window does not check for updates. Clean-machine install, rollback, and proxy drills stay in wave 78.

## Delivered in v0.20.1

Exclude known oversized files from lineup budgets before approval, including when preserving for a larger host.

## Delivered in v0.20.0

[Plan a lineup](getting-started.md#choose-a-lineup-for-your-hardware) against remaining storage, transfer and memory limits. Start transfers with a small checkpoint and adapt to slower routes. Keep runtime qualification and additional source adapters open.

[Inspect a system watch](headless-linux.md#check-a-system-watch-when-the-disk-is-missing) without opening the vault. Compare the expected disk, timer trigger and observed watch outcome separately. The per-user scheduler now labels a Linux trigger explicitly. The reboot and unattended operation qualification remains open in [#80](https://github.com/blisspixel/ModelPrepper/issues/80).

## Delivered in v0.19.0

[Check access to one pinned weight file](getting-started.md#check-access-to-one-weight-file) and replay dated observations offline. Compare recovery declarations against a saved review from Settings or the CLI. Further feed adapters and automated curation remain open in [#80](https://github.com/blisspixel/ModelPrepper/issues/80).

## Delivered in v0.18.0

Preview an [Ollama explanation](getting-started.md#optional-ollama-explanation) offline. Send selected counts and disk state explicitly to a trusted loopback server. Keep model advice outside the approval flow. Public scouting, recommendations and automated actions remain separate work.

## Delivered in v0.17.0

Follow progress and stop selected desktop jobs between files. Check storage margins and detect swapped folders during setup. The [recovery observations](validation-drills.md#december-2026-recovery-observations) cover a full filesystem and a fresh guest on the same host.

## Delivered in v0.16.0

The [offline tool guides](offline-tools.md) cover model use, local agents, coding, weight modification and recovery. Restore a saved tool set from Library or the CLI into a new folder with a separate confirmation. Linking model plans to exact saved tool sets starts in Wave 54 below.

## Delivered in v0.15.0

1. Find missing, damaged and unchecked runtime or model files with [readiness diagnostics](getting-started.md#check-offline-readiness).
2. Get an [offline briefing](getting-started.md#local-briefing) on a small host without loading model names, manifests or publisher prose.

## Delivered in v0.14.0

1. Preview the intended schedule from Settings and the CLI, catch download hours that miss every planned start and preserve timer files on failed replacement. Preview is available on main. Verify installed state separately.
2. Inspect a retained GGUF selection offline ([#188](https://github.com/blisspixel/ModelPrepper/issues/188)). The [bounded CLI inspection](getting-started.md#inspect-a-saved-gguf) accounts for selected files and compares template digests without interpreting instructions. Keep structural findings separate from hashes and runtime tests.
3. Use the same inspector in desktop and CLI workflows. Keep local tools with a reviewed copy step. Prioritize preserved originals and access changes in Library. Stage service downloads on the data disk by default in the headless example.

## Current delivery order

Waves 70 through 76 record earlier implementation and regression work. Use the remaining qualification steps and waves 77 through 81 to plan new work. Run offline fixtures and native CI for each change. Record the exact binary and platform for each manual drill.

| Wave | Scope and dependencies | Exit evidence |
| --- | --- | --- |
| 70 to 74 | Integrated discovery and locator hardening, desktop tool linking and snapshot replay, the notice picker and the MCP and terminal migration guard. | Reject hostile metadata, keep saved and verified states separate, and show no network contact or grant on replay. |
| 75 | Completed preview maintenance and first-use fixes (#214, #218, #219, #222, #223, #225, #226). | Exercise missing files, busy writers, disconnected disks and rate limits with fixtures. Check the first action at 360 px, decision labels, guide links and notice scope. Verify Arabic rendering and 200% scale manually. |
| 76 | Qualify job control and keyboard access ([#215](https://github.com/blisspixel/ModelPrepper/issues/215), [#216](https://github.com/blisspixel/ModelPrepper/issues/216), [#220](https://github.com/blisspixel/ModelPrepper/issues/220), #221, [#150](https://github.com/blisspixel/ModelPrepper/issues/150)). Desktop shortcuts, popup-safe Escape, scroll-to-focus, AccessKit labels, and progress checkpoints are implemented. Physical multi-OS checks stay open. | Show progress at file boundaries, preserve restartable work, test close during sealing and failed writes, and check Tab, Escape, reduced motion and screen readers on each OS. Verify schedule paths without installing a timer. |
| 77 | Qualify storage and recovery before automation (#80, #107, #29, #134, M1 to M6). Setup checks primary and backup identities. Repeat waves 59 and 60 on [small, removable and large volumes](storage-layouts.md) with independent media. | Measure actual and reserved bytes after interruption, full disk and remount. Recover with the original disk absent, reject a stale locator and run a task with empty caches and networking disabled. Record hardware, digests, elapsed time and failures. A second virtual disk alone cannot prove independence. |
| 78 | Qualify distribution and onboarding (#112, #136, #137, #224, M7). Require waves 76 and 77 for stable. | Verify tag, workflow, source commit and both checksum lists before execution. Exercise rollback, schema upgrades, explicit desktop update, proxy failure without direct fallback and a timed ten-minute plan on clean hosts. Keep previews separate until the owner approves stable. |
| 79 | Exercise optional interfaces (#19, #151, M9) independently of stable. | Compare an installed read-only host session with CLI counts, reject writes and hostile prompts, and record shell click, Escape, disable, restart and removal on a test desktop. |
| 80 | Build deterministic collection selection and protected retention (#140, #134, M8). Gate removal on wave 77. | Compare dry runs for shared bases, stale events, missing replicas, budgets and pinned revisions. Prove reversible recovery and protect the last verified copy before enabling any removal. |
| 81 | Qualify one additional source at a time (#134, M10). [#158](https://github.com/blisspixel/ModelPrepper/issues/158) closed with offline manifest checks. | Test a live recovery, including shared origins, changed paths, incomplete evidence and damaged bytes. Require immutable identity, rights and complete inventory before transfer. Keep sharing deferred. |

Across all waves, review duplicate dependency paths and maintenance advisories (#148, #177) before 2027-03-12. Remove allowances when the graph converges. Keep M0 checks active throughout.

## Preservation milestones (Waves 54 to 65)

These are the original build and qualification milestones after v0.16.0 (following historical Waves 1 through 53 and the v0.4.0 through v0.16.0 preview releases). Finish one reviewable slice at a time. Test with tiny offline fixtures, refresh affected captures, run hosted checks on the PR and merged `main`, then remove the branch. Record the exact revision and what remains untested. Group useful changes into [verified previews](release.md#preview-releases).

Phase 2 physical and VM qualification drills (Waves 59 and 60) can run on a real Linux host or VM in parallel with Phase 1 code slices, and they gate stable Version 1 alongside Waves 54 through 58.

### Phase 1: Complete the core preservation loop (CLI and desktop parity)

| Wave | Focus and tracking | Build and dependency rationale | Exit evidence |
| --- | --- | --- | --- |
| 54 | Link model plans to saved tool sets ([#29](https://github.com/blisspixel/ModelPrepper/issues/29), [#134](https://github.com/blisspixel/ModelPrepper/issues/134)) | CLI and desktop landed (`link-tools` and `tool-links` in catalog schema 10, plus desktop `Linked tools` view with on-disk verify toggle): associate exact preserved model plans with kept tool sets, keeping saved, disk-verified (`--verify`) and tested (`untested`) states strictly separate. Independent outage drills continue in Wave 60. | Offline fixtures bind a model plan to a tool set, separate saved/verified/tested states, detect independent model or tool damage, and never transfer test results across selections or runtimes. |
| 55 | Complete host scheduling lifecycle ([#107](https://github.com/blisspixel/ModelPrepper/issues/107), [#150](https://github.com/blisspixel/ModelPrepper/issues/150), M7) | CLI and desktop preview polish landed: `schedule status` compares host scheduler state and on-disk unit files against saved configuration (`active`, `paused`, `drifted`, `absent`, `unverified`) with `next_run`/`last_run` and missed-check guidance; `schedule pause` and `schedule resume` toggle the timer without deleting unit files; `remove` cleanly reports `absent` on real hosts; rollback reloads systemd and re-bootstraps prior launchd plists; desktop Settings preserves the schedule preview binary across saves and shows the preview digest. | Injected host-runner tests for systemd, launchd and Task Scheduler verify installed vs configured state, pause/resume/remove/rollback and missed-check reporting without enabling a live timer in CI. |
| 56 | Explicit revision protection and custody locks ([#134](https://github.com/blisspixel/ModelPrepper/issues/134), [#140](https://github.com/blisspixel/ModelPrepper/issues/140)) | CLI, catalog schema 11 and recovery landed: `protect` and `protected` record explicit owner pins in `protected_plans` and mirror a `.modelprepper-protected.json` recovery sidecar on mounted writable custody and replica bundles (without altering `modelprepper-bundle.json`), surfacing in `status`, `Overview`, and `collection custody` (`explicitly protected`). Every saved model stays kept by default. | Protected revisions survive backup/restore, replication and offline bundle rebuild, appear distinctly in `status` and `protected`, and block future retirement paths. |
| 57 | First-copy onboarding, offline hardware fit and route clarity ([#136](https://github.com/blisspixel/ModelPrepper/issues/136), [#137](https://github.com/blisspixel/ModelPrepper/issues/137)) | CLI landed: `add --starter` probes local hardware offline (disk and RAM, allowing unknown memory), displays a dated starter list with separate disk/memory fit and local-folder `verify-local`/`adopt` guidance, and `add` previews show the publisher destination (`huggingface.co`) alongside the network route before any contact without echoing credentials or private paths. | Offline fixtures cover hardware probe (known and unknown RAM), starter-list preview with and without a vault, proxy refusal without path or credential leakage, and the ten-minute new-operator planning walkthrough. |
| 58 | Desktop recovery parity and accessibility ([#150](https://github.com/blisspixel/ModelPrepper/issues/150), M7) | Core parity landed: `catalog-restore` and desktop `Job::RestoreSnapshot` restore standalone catalog snapshots with optional SHA-256 and SQLite integrity/volume verification into a missing catalog; desktop Settings adds explicit `Check host timer` status inspection (`active`, `paused`, `drifted`, `absent`, `unverified`, next/last run, and guidance). Manual keyboard/DPI/screen-reader and clean-machine portable archive qualification on Linux, Apple silicon and Windows remain physical-host gates. | Desktop and CLI fixtures cover snapshot restore and scheduler status; manual accessibility and scaling checks on all three OSes remain open before v1.0. |

### Phase 2: Physical host, VM and Version 1 qualification

| Wave | Focus and tracking | Qualification scope and rationale | Exit evidence |
| --- | --- | --- | --- |
| 59 | Real-host storage, workspace and failure drills ([#80](https://github.com/blisspixel/ModelPrepper/issues/80), [#107](https://github.com/blisspixel/ModelPrepper/issues/107), M6) | On a real headless Linux host or VM (using [docs/headless-linux.md](headless-linux.md)) and target desktop OSes, qualify UUID-bound data mounts, detached/replaced disk refusal, full-disk handling, HDD/spindle timing, and peak staging/publication workspace on shared and separate disks for single-file and sharded transfers. Required to measure `workspace_bytes` and close M6. | Dated logs in [validation drills](validation-drills.md) with exact binary revision, mount UUIDs, host and guest free space before/peak/after, and observed failure refusals. Keep `workspace_bytes` null until measured. |
| 60 | Independent-media restore and offline runtime task drill ([#29](https://github.com/blisspixel/ModelPrepper/issues/29), [#80](https://github.com/blisspixel/ModelPrepper/issues/80), M3/M4) | With networking disabled and external caches empty, restore a sealed small GGUF and pinned CPU runtime (such as `llama.cpp`) from genuinely independent media (not a VM snapshot on the same physical disk), verify hashes, run an asserted offline task, remove a runtime-only file to name the failure, restore it and repeat. | Recorded executable, model and supporting-file hashes, exact command, task assertion, failure/recovery proof and elapsed time in [validation drills](validation-drills.md). |
| 61 | Version 1 release qualification and signer verification ([#112](https://github.com/blisspixel/ModelPrepper/issues/112), [#107](https://github.com/blisspixel/ModelPrepper/issues/107), M7) | Repeat clean-machine install, cancel, upgrade, snapshot restore and consumer-path release signer/provenance verification before first execution on Windows x64, macOS Apple silicon and Linux x64/ARM64. Publish stable `v1.0.0` only after M0 through M7 and owner approval pass. | Clean-machine drill receipts per OS, verified `SHA256SUMS`/`SHA512SUMS` and build provenance attestations, and explicit owner sign-off. |

### Phase 3: Post-v1.0 library management, interfaces and broader preservation

| Wave | Focus and tracking | Build and dependency rationale | Exit evidence |
| --- | --- | --- | --- |
| 62 | Built-in library management with protected stash ([#140](https://github.com/blisspixel/ModelPrepper/issues/140), M8) | Dry-run retention and protected-stash preview landed (`retention-preview`, `src/vault/retention.rs`): classifies custody into `stash` (explicit pins, upstream events, recovery history gaps) and `regular` pools offline, evaluates `keep-all` vs `make-room`, `keep-revisions` (min 1), `stash-cap` warnings, non-upstream baselines, newest revision, and declared-base dependents without deleting or mutating anything. Automatic deletion/reversible trash removal remains gated until Wave 60 proves independent-media recovery. | Offline fixtures cover dry runs, protected stash caps, explicit pins, upstream-dark repositories, declared-base dependents, non-upstream baselines, and keep-revisions boundaries. Reversible removal stays unimplemented until Wave 60 passes. |
| 63 | Keyboard-first TUI and read-only agent integrations ([#151](https://github.com/blisspixel/ModelPrepper/issues/151), M9) | Read-only stdio MCP server (`modelprepper mcp`, initially 10 tools, 12 in v0.27.0, 13 in source) and keyboard-first read-only terminal view (`modelprepper tui`, `src/tui.rs`) landed: zero-dependency offline terminal interface across 6 tabs (`Overview`, `Models` with `/filter`, `Alerts`, `Protected`, `Retention` dry-run, `Tools`), non-interactive `--once` snapshot mode, and stdio MCP server with `readOnlyHint: true`, bounded 64 KiB lines, and config bound at launch. Approval and writes remain unavailable over MCP and TUI pending comparison with desktop and CLI confirmation paths. | MCP stdio tests and TUI session/CLI tests cover protocol handshake, the read-only tool set, malformed/oversized input, unauthorized write-tool refusal, tab navigation, filtering, and `--once` rendering. The plugin folder remains instructions-only. |
| 64 | Offline localization catalog and multilingual checks (Language access) | Offline message catalog, CLI command, and desktop Settings selector landed (`src/i18n.rs`, `modelprepper languages [--lang TAG]`, MCP `catalog_languages`, persistent `desktop-language` override): zero-dependency catalog covering setup, review vs approval, and recovery across 50 languages with native names, `MODELPREPPER_LANG` / system-locale detection, guaranteed non-blank English fallback, and Unicode LRI/PDI bidi isolation (stripping hostile bidi controls and line/paragraph separators) for technical tokens. Full screen-by-screen UI localization, speaker review of initial drafts, complete translations, and OS font/screen-reader verification remain open. | Automated missing-key checks (never blank warnings), bidi/mixed-script tests (Arabic with repository ID and hostile bidi/separator stripping), CLI/MCP/desktop smoke tests, and per-locale draft/verified coverage summaries pass offline. |
| 65 | Bounded discovery, optional model news and offline recovery locators ([#158](https://github.com/blisspixel/ModelPrepper/issues/158), [#80](https://github.com/blisspixel/ModelPrepper/issues/80), [#134](https://github.com/blisspixel/ModelPrepper/issues/134), M8/M10) | All three bounded untrusted-input tracks landed: (1) offline recovery locator qualification (`verify-locator`, `src/locator.rs`, and `openface` in `resources/model-sources.json` / `docs/model-sources.md` for [#158](https://github.com/blisspixel/ModelPrepper/issues/158)), (2) bounded manual offline model news reader (`news-check`, `src/news.rs`), and (3) bounded paginated Hugging Face discovery with the original schema-1 snapshots (`discover-hub`, `src/hub_discovery.rs`: explicit query, 1 MiB/page and 5-page ceilings, same-origin `Link` pagination, partial-scan handling, offline `--from-snapshot` replay, `ranked: false`, `absence_implies_removal: false`, `transfer_authorized: false`). See [source changes after v0.28.0](#source-changes-after-v0280) for chronological snapshots and inbox comparisons. | Synthetic fixtures cover complete/stale/derivative/partial/conflicting/piece-root/mirror-only recovery locators, contradictory/stale/unavailable/deceptive-link/repeated news feeds, and paginated/interrupted/off-origin-link discovery snapshots. |

### Ongoing maintenance and independent tracks

- **Dependency holds (recheck before 2027-03-12):** Track [#148](https://github.com/blisspixel/ModelPrepper/issues/148) (`windows-sys` 0.61 and `windows-link` 0.2 duplicates in `deny.toml`) and [#177](https://github.com/blisspixel/ModelPrepper/issues/177) (desktop transitive duplicates and AccessKit D-Bus maintenance).
- **Optional Omarchy presence chip ([#19](https://github.com/blisspixel/ModelPrepper/issues/19)):** Repository tests and `qmllint` pass on `main`; live Omarchy session checks stay tracked independently and are not installed or authorized.
- **Continuous hygiene:** Privacy checks, regression fixes and lockfile security updates apply across every wave. No milestone is fully qualified until its physical and clean-machine evidence is recorded.

## Shared interface priorities

[User workflows and interface coverage](workflows.md) define the common outcomes. Library, CLI status and JSON now share one local overview. Desktop settings use the same policy checks as the CLI. Keep these decisions in the Rust library as terminal and agent clients grow.

1. Scheduling lifecycle after preview (`schedule status`, `pause`, `resume`, `remove`, desktop `Check host timer`) landed; real-host OS qualification remains open.
2. Explicit revision protection (`protect`/`protected`, schema 11, `.modelprepper-protected.json` recovery sidecars, desktop pin/unpin) and dry-run retention previews (`retention-preview`) landed while keeping every saved model by default.
3. Keyboard-first read-only terminal view (`modelprepper tui`) and read-only stdio MCP (`modelprepper mcp`) landed on the same reports; reviewed write paths remain deferred pending confirmation parity.

## Language access

The [offline first steps](start.md) are drafts, and the compiled 50-language offline catalog (`modelprepper languages` and desktop Settings selector) covers key setup, review, and recovery notices while full screen-by-screen localization remains in English. Aim for at least 50 complete languages, with room for any community to contribute. Count languages separately from regional and script variants.

1. Build one offline message catalog for desktop and human CLI output. Start with setup, recovery and the difference between review and approval. Use system language with an explicit override, native names and a consistent way back to English. Keep identifiers, commands, JSON keys and machine values stable.
2. Test actual font coverage, shaping, bidirectional text, plural forms, screen readers and expanded text on every platform. Isolate paths, amounts and hashes from translated text. Test mixed scripts, including Arabic with a repository ID. Never silently replace a missing warning with blank text.
3. Invite speaker review, including for ʻōlelo Hawaiʻi and Latin. Seek Diné Bizaad guidance from speakers and respect terminology and community preferences. Welcome historical and constructed language projects such as Old Norse and Klingon. Mark draft coverage per screen. Ship tested drafts as they become useful. Track terminology and consent wording checks separately from optional speaker feedback.
4. Keep translated help available on disk. Check model capability separately with an owner-chosen task in each needed language. An English-only drill cannot establish multilingual readiness.

## Optional model news and recommendations

Use the [source build review commands](#source-changes-after-v0280) to compare dated observations and pinned file identities. Next, group related variants for review while keeping each repository, commit and file selection visible. Distinguish changed terms, changed weights and documentation-only edits. Flag incomplete shard sets for another check. A host scheduler can run publisher inbox scans. Built-in scheduling of these scans and optional local classification remain future work.

The [news skill](agent-skills.md) supports a manual research pass in an external host. Keep built-in news separate from access alerts. Start with opt-in sources, dated citations and deduplicated reports. Show the original publisher announcement, release files and independent reporting separately. Treat external text as untrusted data. A headline cannot establish that a model was removed.

1. `news-check` already reads saved feeds offline. Preserve source, date, link and retrieval outcome in future summaries. Test contradictory articles, stale copies, unavailable feeds, deceptive links and repeated stories. Keep background requests disabled by default.
2. Let users describe tasks and storage limits. Compare local filters and any optional classifier on independent examples. Record missed candidates, false positives, unknown answers, memory, latency and repeatability. Keep the full list available when the classifier fails or disagrees. A small device should work without an inference runtime.
3. Make remote analysis a separate opt-in. Show the outgoing public excerpts before sending. Exclude inventory, paths, credentials and private preferences. Require explicit provider and model choices. If using a [free endpoint](https://openrouter.ai/docs/guides/routing/routers/free-router), refuse paid fallback, handle exhausted limits and disclose [provider privacy considerations](https://openrouter.ai/docs/guides/privacy/data-collection).
4. Keep recommendations in a review inbox. Require a fresh publisher review, exact selection and user authorization before download. No article or model response can run tools, change a schedule or approve a transfer.

## Delivery sequence after the local intake fixes

These are the user-outcome release gates mapped onto Waves 54 through 65 above. The milestone sections below hold acceptance criteria and the numbered waves record history.

| Order | Wave(s) | User outcome and tracking | Evidence to move on |
| --- | --- | --- | --- |
| 1 | 54, 60 | Know what I can use today ([#136](https://github.com/blisspixel/ModelPrepper/issues/136), [#29](https://github.com/blisspixel/ModelPrepper/issues/29)) | Separate estimated disk and memory fit, current file verification, and prior offline results. Preflight names retained files that need attention and suggests a fix. Test two representations of one model, a changed runtime and a missing runtime. Both `publisher-safetensors-text-v1` and `selected-gguf-v1` readiness profiles are implemented; cross-OS and independent-media offline task drills remain open. Never transfer a result across selections. |
| 2 | 57, 59 | Know what a download will cost ([#107](https://github.com/blisspixel/ModelPrepper/issues/107), [#137](https://github.com/blisspixel/ModelPrepper/issues/137)) | Show the route and destination before contact. Recheck proxy refusal and keep user paths out of shared diagnostics. Measure peak staging and publication on shared and separate disks for one file and shards. Compare retries with the reservation and observed reads. Keep `workspace_bytes` null pending measurements. |
| 3 | 57 | Keep my first useful copy ([#136](https://github.com/blisspixel/ModelPrepper/issues/136)) | Probe hardware offline and allow unknown memory. Connect a dated, pinned starter list to the `add` preview and guide users with existing folders through local verification. Prefer a small practical copy first without blocking archival originals. Recheck rights and identity before a separate approval. A new operator can explain cost, exclusions and next action in ten minutes. |
| 4 | 56 | Keep evidence when access changes ([#134](https://github.com/blisspixel/ModelPrepper/issues/134)) | Bundle recovery now flags missing publisher history and protects those repositories in custody reports. Preserve exact event dates and pins through independent recovery evidence. Test a temporary outage separately from a missing revision. Show the last verified copy and warn when protection is incomplete. Never infer a reason for removal. |
| 5 | 59, 60 | Recover a working task ([#80](https://github.com/blisspixel/ModelPrepper/issues/80), [#29](https://github.com/blisspixel/ModelPrepper/issues/29)) | Refuse missing and replaced mounts, recover after restart, then restore from independent media with the original unavailable. Block networking, empty caches, remove a runtime-only file and name the failure. Restore it and repeat an asserted task with the exact weights, runtime, template and target. Record evidence in [validation drills](validation-drills.md). |
| 6 | 55, 58 | Use the same decisions on desktop ([#150](https://github.com/blisspixel/ModelPrepper/issues/150)) | The [desktop preview](desktop.md) covers setup, source review, explicit approval, foreground transfers with pause and resume, and disk verification. It also handles catalog snapshots, local checks and copies, and verified replicas. Existing vaults can register additional disks. A missing catalog can be rebuilt from the original configuration and marked volumes. Library now includes copy filters, backup counts and source history. Exercise snapshot restoration into a missing catalog and the explicit **Check host timer** action in Settings. Test keyboard use, scaling and screen readers on Linux, Apple silicon and Windows. Qualify unsigned portable archives and source builds on clean machines. Defer publisher signing until developer accounts are available. Keep CLI and headless use independent. |
| 7 | 61 | Install, update and recover reliably ([#112](https://github.com/blisspixel/ModelPrepper/issues/112), [#107](https://github.com/blisspixel/ModelPrepper/issues/107)) | Repeat clean install, cancel, upgrade, snapshot restoration and offline task drills on supported platforms. Retain source and offline verification material. Distinguish hosted CI from physical tests. Stable release requires M0 through M7 and owner approval. |
| 8 | 62 | Manage a growing library ([#140](https://github.com/blisspixel/ModelPrepper/issues/140)) | Bound collection intake before selection. Show protected usage and a dry run first. Test interruptions, dependency pins, final copies, a full stash and reversible removal with separate authority. No automatic retirement before recovery is proven. |
| 9 | 63, 64, 65 | Extend only the proven operations ([#134](https://github.com/blisspixel/ModelPrepper/issues/134), [#151](https://github.com/blisspixel/ModelPrepper/issues/151), [#19](https://github.com/blisspixel/ModelPrepper/issues/19)) | Compare a bounded offline locator against independent publisher hashes. Keep initial agent access read-only over stdio. Localize desktop and CLI output with one offline catalog. Validate the optional presence display separately with session permission. No sharing or torrent transport. |

Privacy, regression fixes and dependency updates apply throughout. Recheck the [Windows dependency exception](https://github.com/blisspixel/ModelPrepper/issues/148) and [desktop dependency review](https://github.com/blisspixel/ModelPrepper/issues/177) before 2027-03-12. A blocked physical drill stays open while independent work proceeds. No milestone is fully qualified.

### Why the evidence is separate

The [GGUF format](https://huggingface.co/docs/hub/en/gguf) describes the stored representation. A runtime has its own model, context and device options, as in the [llama.cpp CLI](https://github.com/ggml-org/llama.cpp/blob/master/tools/cli/README.md). The [Transformers offline guide](https://huggingface.co/docs/transformers/en/installation#offline-mode) also illustrates how cached files can satisfy a load. A useful drill starts without those caches. A reported earlier task never means the current inspection ran a model.

## December 2026 delivery plan

The A through F labels below map earlier work to the tracker. Track remaining evidence in [issue 107](https://github.com/blisspixel/ModelPrepper/issues/107).

A headless Linux server with a separate data disk is a primary deployment target. A virtual machine is optional. Keep the same native application usable on Windows, macOS and Linux. An optional container packages that application; it does not become a required runtime or a second implementation. Hugging Face is the first publisher adapter. The [preparedness portfolio](archive-policy.md#preparedness-portfolio) retains archival originals, practical local representations and owner-selected behavioral derivatives separately. External clients and other sources meet the same identity, rights and recovery contracts.

| Wave | Status | Deliverable | Exit evidence |
| --- | --- | --- | --- |
| A | Done | Sync the machine, fix first-run errors and help grouping (#103, #105), and refresh captures. | Native lint/tests, documentation checks and hosted CI including 80% line and branch coverage. Merged and branch removed. |
| B | Done | Make scheduled watch failures observable to automation, retaining per-source results. | Offline fixtures distinguish a failed source/fetch from a normal proposal or budget pause. Text and JSON agree on process failure. |
| C | Packaging done; v1.0 open (Wave 61) | Prepare release qualification with native artifact checks, checksums, source revision, dependency notices and provenance. | Installer and recovery fixtures pass and preview releases carry checksums and provenance. Stable v1.0 remains gated on clean-machine, accounting and offline-task drills. |
| D | Units and fixture done | Prepare an unprivileged Linux system service profile with an identified mount, durable local catalog, bounded execution and logs. Assess an optional container using the same CLI and ordinary bind-mounted files. | Units, Proxmox/Linux helpers and container fixture validate in Linux CI. No installed timer or running VM is claimed. A writable container layer is not an accepted catalog filesystem. |
| E | Open (Waves 59 and 60) | On a test host, qualify restart, missing/replaced mount, full disk, independent replica recovery, clean-cache offline use, host/guest space and disk timing (#80, #29). | Dated logs, exact executable/model/runtime identities and observed failure results. A VM snapshot on the same physical disk is not an independent backup. |
| F | Bounded discovery and offline comparison implemented. Summarization and additional adapters remain open. | Compare dated publisher snapshots, match pinned reviews and investigate missing files. | Keep page limits and unknown identities visible. Establish rights, complete inventory, measured bounds and explicit approval separately. Discovery cannot authorize downloads or deletion. |

The next engineering gates for automatic preservation are durable accounting before transfer, qualified workspace/network bounds, and verification that approvals stay within those bounds. Operator approval binds the reviewed selection, measured connection limits, policy and volume. The remaining measurements are separate qualification work. A timer alone cannot keep a curated vault current. Ranking, arbitrary model formats, arbitrary URLs and third-party indexes are not qualified adapters. Use data-only interchange and optional external tools before adding protocol stacks or mandatory services. Live platform evidence can leave a release blocked after all repository checks pass.

## Transfer history and remaining qualification checks

Run one slice at a time. Merge after the slice's checks pass, then verify CI on
the resulting main commit before opening the next slice. Keep deployment
observations in [validation drills](validation-drills.md) and track closure in
[issue 107](https://github.com/blisspixel/ModelPrepper/issues/107).

| Order | Slice | Exit evidence |
| --- | --- | --- |
| 1 | Account for publication retries | Landed in [PR 111](https://github.com/blisspixel/ModelPrepper/pull/111). Verified files reduce required copy space. Damaged files earn no credit. |
| 2 | Stage lifecycle and workspace admission (Wave 45) | Landed. Stage directories are isolated per plan and cleaned up after custody commit; stage and shared-device workspace admission run before fetching. |
| 3 | Accurate planning, split subfolder GGUFs, targeted hashing, and readiness byte visibility (Wave 46) | Landed. Deduplicated `budget` and `kit` physical totals, subfolder split GGUFs with per-selection seal layout, targeted SHA-256 hashing without redundant SHA-1, and `readiness` `verified_bytes`/`unverified_bytes`. |
| 4 | Bounded resumable transfers and wire-byte accounting (Wave 47) | Core transfer slice landed: remaining unstaged payload on cross-week retries, bounded 256 MiB segments with in-run retries, `O(N)` incremental session SHA-256, and UTC-aligned `launchd`. Schema 9 counts [payload reads](storage.md#transfer-budget) and flags missing measurements. Child-process tests stop before a request, after one body byte and after publication. Peak storage and power-loss qualification remain open. |
| 5 | Scoped policy digest for grants and reviews (Wave 48) | Landed. `modelprepper.policy.v2` excludes `watches`, `catalog_path`, non-default `volumes`, and reserved `max_parallel_files`; dropped-grant reasons are reported in `watch` and `fetch`. |
| 6 | User-run `update` command and checksummed release packaging (Wave 49, #112) | CLI and workflow landed: `update` / `update --check` with `SHA256SUMS` + `SHA512SUMS` verification, confirmation, prerelease isolation, source-checkout guidance, and `.github/workflows/release.yml` with provenance attestations. Stable publication remains gated. Version 0.x previews are separate. |
| 7 | Bind operator approval, wire-byte catalog schema, and qualify live release gates | Operator approval is available. Qualify peak workspace and response-body byte accounting separately. Repeat clean setup, recovery, independent-media, and offline runtime task drills on supported systems (#80, #29). |

Keep bounded discovery and alternate-source intake behind the transfer and release
gates. The optional live Omarchy checks remain tracked independently in #19.

1. **Transfer accounting.** Schema 9 records payload reads separately from reservations. Keep the child termination, concurrent admission and cross-week fixtures. Measure peak workspace and check real disk faults before automated admission.
2. **Bind operator approval to measured limits.** Measure peak staging occupancy for the complete selected set, including coexistence with partial files and publication artifacts. Keep `workspace_bytes` null until measured. Review a tiny single-file case first, then a sharded case. Require a changed inventory, volume marker, policy or budget to invalidate approval before transfer. Treat a container filesystem and an attached VM disk as distinct qualification environments.
3. **Preserve bounded discovery.** Keep the explicit query, per-run limits, retrieval time and candidate order. Test page-window changes separately from access loss. Resolve shortlisted entries individually to immutable revisions and review the complete inventory, rights and file identities. Keep publisher originals, practical quantizations and selected behavioral derivatives separate.
4. **Qualify donor acquisition.** Use [offline recovery locators](contracts.md#offline-recovery-locator-qualification) to compare manifests against independent publisher hashes. For a separately acquired donor folder, use `verify-local --config FILE --plan PLAN --path DIR` against the saved review before adoption. Test a missing shard, changed bytes, a moved branch and a torrent identity without a publisher file checksum.
5. **Qualify one restored task on an isolated host.** Pin a CPU-capable llama.cpp build and a small GGUF with known rights. Pass the explicit local file to the [llama.cpp CLI](https://github.com/ggml-org/llama.cpp/blob/master/tools/cli/README.md). Start with empty caches and blocked networking. Record executable, model and supporting-file hashes, the command and a task assertion. Repeat from an independently restored copy with the original media unavailable. Record mount UUID, physical failure domain, guest and host space, and elapsed time. Test refusal when a mount is absent or replaced. Keep this evidence under #29 and #80. Keep #19 scoped to observing presence in a live Omarchy session.

## Work waves

These are historical checkpoints. The transport constraints and the 7 November 2026 source check are in [transfer-spike.md](transfer-spike.md).

| Wave | Closes | Do | Why it is next |
| --- | --- | --- | --- |
| 1 | Honest previews | Done. A successful `selected-gguf-v1` selection carries root license and notice files. `examples/budget.json`, `examples/recipe.json`, and `examples/readiness` are what getting-started runs. | The frozen set is what a later seal copies. A GGUF plan that drops license text would store a derivative the rights gate does not allow. |
| 2 | One-file ceiling | Done. The agent records 128 KiB TLS input and output buffers. rustls 0.23.46 contributes 16 KiB of received plaintext and 64 KiB of outgoing buffer. The segment reader copies at most 64 KiB. A loopback socket measures kernel receive and send buffers. A ranged GET sends no `Accept-Encoding`, and a ranged response that is not 206 is not appended. A full GET above 50 GB stays outside this path. `workspace_bytes` stays null. | The charged segment allowance is not a bandwidth ceiling. Approval cannot depend on an unmeasured number, and the measured figures still do not cover every selected file. |
| 3 | One revision, staged | Done. One frozen set is staged as one checkpoint session per file, including license and notice. Part files stay part files. There is no seal and no fetch command. | One successful file does not prove a revision. The set is the set adopt already freezes. |
| 4 | One bound approval | Done. One grant names that plan, the measured connection bounds, the per-file staging bound, the volume UUID, and the policy digest. The grant is dropped when any of those change. `decide` still cannot approve a transfer, and there is no fetch command. | A grant that survives a changed file set can store bytes nobody reviewed. |
| 5 | M3, developer preview | Done. `fetch` stages one granted revision, reserves the volume path, hashes every selected file, writes `modelprepper-bundle.json`, and records custody after the rename. A directory without that file is not a seal. Stops before the rename and before the catalog record retry cleanly. `decide` stays blocked, `transfer_authorized` stays false, and `workspace_bytes` stays null. Readiness on the fixture reports `untested`, not a load. | The sealed folder is what a later restore copies. A drill that claims a runtime load would invent a result this wave does not run. |
| 6 | M4, offline restore | Done. `replica` copies one sealed revision onto another mounted volume and records it only after a full hash. An interrupted copy is not healthy. `rebuild` reads `modelprepper-bundle.json` back into custody and replica rows with no network, including after the catalog file is removed, and does not recreate grants or approvals. A bundle with no provenance stays `sealed bundle (provenance unrecorded)`. `import` records `local-baseline` and does not relabel matching bytes. A second folder on the sealing volume is refused. Failure domains stay unlabeled. | A cache directory or a movable tag is not a second copy. Further revisions wait until this one can be rebuilt. |
| 7 | M5, watches | Done. `watch` runs each configured watch once. A new commit is a new plan, older revisions stay, and a repeated run does not fetch again. A fetch happens only inside a current grant and `max_transfer_bytes_per_period`. Approval stays manual. The ceiling is that byte cap, not a measured rate. An interrupted seal resumes from its reservation and is charged once per UTC week (a cross-week retry reserves only the remaining uncommitted payload). | This is the first time the vault multiplies revisions. The OS timer is wave 9. |
| 8 | M6, disks | Done. Status names the filesystem. Catalog and checkpoint writes refuse a network share, FAT or exFAT, an unknown type, and a read-only mount before creating files. Payload writes allow the same local types plus NFS or SMB. | CI checks that the runner temporary directory is ext4, APFS, or NTFS. btrfs, xfs, tmpfs, and zfs stay usable. A live share was not mounted. HDD timing was not measured. A full volume still returns `insufficient_space`. A missing disk still receives no later write. |
| 9 | M7, version 1 | Done. `schedule preview` shows the weekly timer that runs one `watch` pass. `schedule install` writes it and enables that timer only when the preview digest matches. `schedule remove` deletes that timer only. systemd, launchd, and Task Scheduler text are tested. | CI injects the host runner and does not enable a live timer. Packages, clean-machine setup, and a recovery drill on each OS remain open. The timer does not approve a transfer. |
| 10 | M8, explicit collection | Done. `collection preview` lists the entries in a shared TOML file. A hub URL is normalized. The revision text is checked and not resolved. An unknown schema is reported and the file is left unchanged. | Nothing is downloaded, stored in the catalog, or reserved. Discovery and ranking stay open. |
| 11 | M8, representation name | Done. A collection entry may name `original-required`, `original-preferred`, or `selected-derivative`. An absent name stays null. Any other value is refused. | The preview does not defer a candidate, substitute a derivative, or reserve bytes. Discovery and ranking stay open. |
| 12 | M8, category ceiling | Done. A collection may name one byte ceiling for each kit slot. `bytes` may be zero. A repeated category is refused. | The preview records the number and does not charge entries, reserve bytes, or assign an entry to a slot. Discovery and ranking stay open. |
| 13 | M8, declared base | Done. An entry may name `base_repo` and `base_revision`. A hub URL is normalized. The revision text is checked and not resolved. A missing repository, or an entry naming itself, is refused. | `base_preserved` stays false. The preview does not fetch the base or treat the entry as proof that the base is preserved. Discovery and ranking stay open. |
| 14 | M8, repeated base | Done. Two or more entries that name the same established base are listed once with that entry count. A missing revision is not grouped. | `deduplicated` stays false. The preview does not drop an entry or claim a byte saving. Discovery and ranking stay open. |
| 15 | M8, category names | Done. An entry may name one or more kit slots. A repeated name is refused. An absent list stays empty. | The preview records the names and does not charge a ceiling or reserve bytes. Discovery and ranking stay open. |
| 16 | M8, evaluation attribution | Done. An entry may name `evaluation_source`, `evaluation_name`, and `evaluation_value` together. A partial attribution is refused. | `ranked` stays false. The text is not a score, and the preview does not order entries by it. Discovery and ranking stay open. |
| 17 | M8, evidence statement | Done. An entry may say `evidence` is `present` or `missing`. An absent statement stays null. | `evidence_checked` stays false. The preview does not open files to confirm the statement. Discovery and ranking stay open. |
| 18 | M8, provenance statement | Done. An entry may name `provenance` as conversion or training text. An absent statement stays null. | `provenance_verified` stays false. The preview does not check the statement. Discovery and ranking stay open. |
| 19 | M8, stored list | Done. `collection store` writes a schema 1 list into the catalog. `collection show` reads that name back. An unknown schema is not stored. The same name replaces only that list. | Catalog schema 7 holds the rows. A failed write leaves the previous list. Custody and archived revisions stay. The stored fields are still not applied. Discovery and ranking stay open. |
| 20 | M8, stored names | Done. `collection list` pages stored collection names in name order. `--limit` is 1 to 100. `--after` continues after the last name on the page. | `ranked` stays false. The page does not order by evaluation text, entry count, or replica. It does not download. Discovery stays open. |
| 21 | M8, remove one list | Done. `collection remove` deletes one stored name. The report is the list that was deleted. | Custody and archived revisions stay. `replaced` stays false. The command does not download. Discovery and ranking stay open. |
| 22 | M8, custody text match | Done. `collection custody` counts custody rows with the same repository and revision text. Distinct provenance strings are listed in plan id order. | A branch does not match a commit. Files are not hashed. `resolved` stays false. Discovery and ranking stay open. |
| 23 | M8, export one list | Done. `collection export` writes one stored list to a new schema 1 file. Optional fields that were absent stay absent. | The catalog is not changed. An existing output path is left unchanged. The file is not resolved or downloaded. Discovery and ranking stay open. |
| 24 | M8, compare one list | Done. `collection diff` compares one schema 1 file with the stored list of the same name. Comments are ignored. `matches` is true only when the parsed fields are equal. | The catalog and the file are not changed. An unknown schema does not open the catalog. Discovery and ranking stay open. |
| 25 | M8, name revision shape | Done. `collection custody` labels a 40-character lowercase hex revision `commit` and any other accepted revision `name`. | The label is not a resolution and not a hash. A branch such as `main` stays `name` and `custody not recorded`. Discovery and ranking stay open. |
| 26 | M8, report sealed bytes | Done. When every matching custody manifest records `size_bytes` and those totals agree, `measured_bytes` is that sum. | A missing manifest or disagreeing totals stay unmeasured. The ceiling is not charged. No size is invented. Discovery and ranking stay open. |
| 27 | M8, charge a measured ceiling | Done. `collection custody` charges a written category ceiling only when every entry that names it has `measured_bytes`. | An unmeasured entry is left out. A partial sum is not reported. No size is invented. The catalog is not changed. Discovery and ranking stay open. |
| 28 | M8, search explicit constraints | Done. `discover` searches the reviewed source catalog for an explicit role, status, or source id. | Matches stay in catalog order. The command does not rank, download, or approve. The `[discovery]` sketch is not a command. Ranking stays open. |
| 29 | M8, exact text selection | Done. `collection select` keeps stored entries whose category, representation, or evaluation text matches exactly. | Stored order is kept. `evaluation_value` is not a score. `ranked` stays false. The catalog is not changed. |
| 30 | M8, hash one plan | Done. `verify-sealed` hashes one custody plan with the existing file hash. | Other plans are not read. `collection custody` does not become a rehash. Nothing is downloaded. |
| 31 | M8, name matching plans | Done. `collection custody` lists the matching plan ids in plan id order. | A replica row is not listed. Nothing is dropped or merged. The catalog is not changed. |
| 32 | M8, name plan volume and bytes | Done. Each listed plan names its stored volume and its own manifest total when that manifest parses. | Disagreeing plans stay listed. Nothing is retired. The catalog is not changed. |
| 33 | M8, count remaining copies | Done. Each listed plan counts replica rows with that plan id. Declared bases in the same list are counted as dependents. | A replica row is not a custody plan. Counting them does not retire a copy. |
| 34 | M8, block retirement | Done. Each entry names why it is not retired. | No sealed copy, the last sealed copy, and declared dependents are named when they apply. Retirement is not approved. Nothing is retired. |
| 35 | M7, prior catalog schemas | Done. Opening a catalog at schema 1 through 6 moves it to schema 7 and keeps the rows that schema stored. | A file on the volume is not rewritten. Schema 0 and schema 8 stayed refused until wave 50 added schema 8. This is not a clean-machine drill or a release. |
| 36 | Seal hash stays in the tree | Done. `verify-sealed`, replica, import, and seal confirmation refuse a directory symlink. | The outside file is left unchanged. Nothing is retired. This is not a release. |
| 37 | M4, recover a verified local adoption | `replica` packages the reviewed file identities and local-source provenance on the backup. A fixture rebuilds a fresh catalog with only that volume available and hashes the recovered bytes. | Physical media qualification and the offline runtime drill remain open. |
| 38 | M4, inspect a recorded replica | `verify-sealed --volume` verifies the named copy while the primary is offline. Status exposes recovery plan IDs. The installed-binary fixture reconstructs a catalog from only the backup. | The fixture uses temporary directories. Independent media and an actual runtime task remain deployment evidence. |
| 39 | M4, private catalog backup | The native CLI publishes a consistent SQLite snapshot with a checksum. Recovery fixtures restore historical rows and vault identity. | This preserves catalog authority. Independent storage and payload backups are still required. |
| 40 | M4, retained task evidence | `readiness --evidence-log` verifies the recorded version 2 log digest after recovery. Missing or changed evidence makes the prior result stale. | The real task and restored-task observations in #29 remain open. |
| 41 | M4, partial recovery | A fresh rebuild can be retried after a disk returns. A partial scan preserves the confirmed groups, names the missing evidence and exits nonzero. | An operator recovering from one disk can distinguish historical catalog counts from copies the scan confirmed. |
| 42 | M6, interrupted storage writes | Import and replica keep verified staged files, reclaim incomplete scratch and admit the remaining set against current free space. | A stopped writer can otherwise count a partially written shard twice and strand a retry on a nearly full disk. |
| 43 | M4, separate runtime recovery | Readiness checks a retained runtime under an operator-supplied root and reports integrity for each capability. | A restored runtime can live on separate media. The actual offline and restored tasks still need observations in #29. |
| 44 | Agent baseline and roadmap refinement | Done. Adopt the shared `AGENTS.md` baseline v1 and `@AGENTS.md` `CLAUDE.md` (#114), reconcile transfer-budget and reserve wording across `storage.md`, `contracts.md`, and `roadmap.md`, and define sequential waves 45 through 49. | Keeps repository rules, accounting prose, and the delivery order aligned before touching transfer and staging behavior. |
| 45 | Stage lifecycle and workspace admission | Done. `fetch` and `watch` stage each plan under `<stage>/<plan_id>/`, verify stage and shared-device workspace space before fetching, keep unsealed plan stages for resumption, and remove a plan's stage directory after its custody row commits (#116). | A retained stage otherwise blocks every subsequent scheduled revision and holds a second copy of the payload on disk. |
| 46 | Resolved totals, subfolder GGUFs, targeted hashing, and readiness bytes | Done. Deduplicate `budget` and `kit` physical totals on resolved sorted selections with checked slot attribution, enforce destination-volume `max_stored_bytes` (`storage_ceiling_reached`) at `fetch`/`watch` admission (#120), admit nested `.gguf` files grouped by full directory plus prefix, publish per-selection seals under `preserved/<repo>/<revision>/<selection-id>/` with dual-layout `rebuild`/`replica`/`verify-sealed` (#121), skip unused SHA-1 passes (#123), and report `verified_bytes` and `unverified_bytes` in `readiness`. | Fixes split-GGUF overcounting, unselectable 72B+ subfolder quantizations, redundant LFS hashing, and opaque `present_unverified` output. |
| 47 | Resumable O(N) staging, remaining-payload rollover, and UTC-aligned launchd | Done. Keep running in-memory SHA-256 state across segments in `StagingSession` so multi-segment staging runs in `O(N)` hashing, stage in bounded 256 MiB segments with bounded in-run retries (#119), reserve remaining unstaged payload on cross-week retries (#118), convert launchd's Monday 02:05 UTC trigger to local weekday/hour/minute, and fail closed on a pre-epoch clock (#122). | Eliminates exponential all-or-nothing retry overhead, cross-week full-payload double charges, quadratic prefix re-hashing, and eastern-hemisphere Sunday UTC launchd drift. |
| 48 | Scoped policy digest (v2) | Done. Compute policy identity under `modelprepper.policy.v2` over only the plan-relevant configuration projection, leave reserved `max_parallel_files`, `watches`, `catalog_path`, and non-default volumes out of the digest, report dropped-grant reasons in `watch` and `fetch`, and update the frozen regression vector in `docs/contracts.md` (#117). | Operators need to add watches and backup volumes without destroying unrelated grants. |
| 49 | User-run `update`, dual archival hashes, and checksummed release workflow | Done. Add explicit `update` / `update --check` with `SHA256SUMS` and `SHA512SUMS` verification, confirmation, prerelease isolation, and source-checkout guidance (#112), single-pass SHA-256 + SHA-512 bundle hashes, and a manual/tag release workflow with checksummed assets and provenance attestations. | Prepares verified self-update, CNSA 2.0 archival checksums, and multi-platform release artifacts without cutting an unqualified production tag. |
| 50 | Upstream loss is recorded and protects local copies (#134) | Done. `watch` records a dated event when the publisher reports a watched repository or revision missing, private, or gated. Catalog schema 8 stores it. `status` lists it with the local copies and replicas it protects; `collection custody` names it as a reason a copy is not retired. | First slice of #134. Downloads nothing and does not depend on the approval gate. Sharing, recovery locators, tool kits, and the scheduled source snapshot follow one at a time. |
| 51 | Approve and download (#136) | Done. `decide --decision approve` records the grant and the decision together; `fetch` and `watch` download inside the grant bindings, weekly cap, storage ceiling and reserve. Rejecting an approved review cancels it. | First step of #136. Response-body byte accounting and `workspace_bytes` remain open. Per-selection file profiles (#133) followed in wave 53. |
| 52 | Settings (#136) | Done. `settings` and `settings set` for quota, reserve, weekly cap, downloads folder and check frequency with human sizes; default config location; default downloads folder; preserved copies recognized across settings changes. | Check frequency is settable (daily default). Retention with a protected stash is next. |
| 53 | Per-watch file profiles (#133) | Done. A `[[watches]]` entry and `propose` can name `selected-gguf-v1` and the GGUF files to keep, so one vault, one catalog and one quota hold publisher originals beside a practical quantization. A review records its selection and, when files are named or the profile differs from the vault default, its profile, so default review documents and plan ids are unchanged. Its policy digest is the vault policy with that profile and selection applied. | One repository and revision can be watched once per profile and selection. Device fit, a starter list and `setup` are next. |
| v0.4.0 to v0.16.0 | Preview releases (#136, #137, #150, #188, #194) | Done. Delivered network-route privacy controls, first-run `setup` and `add` previews, the native desktop preview (vault creation, review, approval, resumable downloads, catalog snapshots, local checks/copies, backup volumes, replicas, offline catalog rebuild, Library filters, themes, download hours and publisher alerts), schedule preview, offline GGUF inspection, `keep-tools`, readiness repair guidance, `brief`, `tool-guide` and `restore-tools`. | Continues directly into Waves 54 through 65 above. |

## Collection prerequisites

1. Resolving every entry in a collection is a network batch. One `resolve` already exists. Leave the batch alone.
2. Dropping or merging copies, capacity deferral, and stable portfolio selection still need separate policy and recovery checks. A transfer grant cannot authorize removal. The custody report names the blocks and does not retire a copy. That does not complete the M8 acceptance list by itself.

### Headless deployment and qualification

The [Linux runbook](headless-linux.md) maps [issue 80](https://github.com/blisspixel/ModelPrepper/issues/80) onto the existing gates. Start with a supervised intake on an identified disk, then recover a bundle from independent media. Record actual offline task evidence in the [restore drill](validation-drills.md#offline-task-and-restore). Measure guest and host space, restart behavior and HDD elapsed time on the deployment. Durable reconciliation and optional curation follow transfer authorization and release qualification. Native peer transport stays at M10.

These stay open and are not collection waves:

- Version 1 acceptance is still open: clean-machine setup, the ten-minute planning drill, stable release checksums and provenance, and a recovery drill on each OS. Wave 35 proves that opening schemas 1 through 6 reaches schema 7 and keeps their rows. Wave 36 proves a directory symlink is not hashed. Those proofs do not close those live gates. No stable (Version 1) release until those gates hold; v0.x previews are prereleases. Approval is implemented (wave 51). `workspace_bytes` stays null.
- Issue 29 stays open. The [recorded Linux drills](validation-drills.md) include a network-isolated task and cross-host recovery. Repeat on clean target platforms with independent media. A `readiness` report alone cannot demonstrate a new runtime task.
- Issue 19 stays open. The presence chip is on main and is not installed. Live Omarchy session checks are not authorized.

One explicit fetch of one granted plan is `fetch`, added in wave 5, when identity, measured bounds, and publication hold together. `watch` repeats that fetch for configured revisions, one operator-invoked pass at a time, and only inside a grant that is already recorded. `schedule` installs a timer at the chosen frequency only after a matching preview. There is no fetch command before wave 5.

The first fetched revision is a small public safetensors file over ranged HTTPS. Files the Hub bridge cannot return as one URL, including a full GET above the limit recorded in the transfer spike, are outside waves 2 through 5.

These are not waves, and a 7 November 2026 check of hub storage, local model managers, and archival practice did not move them forward:

- A native Xet client, including wrapping `hf-xet`, and adopting `hf-hub` 1.0.0 as the downloader. HTTPS through the LFS bridge still returns Xet-stored bytes. Wrap `hf-xet` only after wave 6, and only for a file the bridge cannot serve. Do not write a second Xet client.
- Cross-revision deduplication, a torrent or peer client, and a second hub. Those are locators for a revision that already has a hash. M10 and the deferred list below still own them.
- A local web UI, ranking, and write-capable MCP remain deferred; bounded Hugging Face discovery (`discover-hub`) and read-only stdio MCP (`modelprepper mcp`) landed in Waves 63 and 65C. A collection preview is wave 10. Wave 19 stores that list. Wave 20 lists the stored names and does not discover or rank them. Wave 21 removes one stored name and does not delete archived revisions. Wave 22 counts matching custody rows and does not hash or resolve them. Wave 23 writes one stored list back to schema 1 and does not change the catalog. Wave 24 compares one schema 1 file with the stored list and does not change either. Wave 25 labels a 40-character lowercase hex revision `commit` and any other accepted revision `name`, and does not resolve or hash it. Wave 26 reports an agreed manifest byte total and does not charge a ceiling. Wave 27 charges a category ceiling only when every entry that names it has `measured_bytes`, and does not charge an unmeasured entry. Wave 28 searches the reviewed source catalog with an explicit constraint and does not rank, download, or approve. Wave 29 selects stored entries by exact text and does not rank them. Wave 30 hashes one custody plan and does not rehash a collection. Wave 31 lists matching custody plan ids and does not drop or merge them. Wave 32 names each plan's volume and its own manifest total and does not retire it. Wave 33 counts replica rows and declared dependents and does not retire a copy. Wave 34 names why an entry is not retired and does not retire it. Wave 35 opens catalog schemas 1 through 6 at schema 7, keeps their rows, and does not rewrite a bundle file. Wave 36 refuses to hash or copy a seal through a directory symlink and does not retire a copy.
- The live Omarchy session checks in issue 19. The chip is already on main. It is not installed, and that session is not authorized.
- Vendor a runtime into the seal. Wave 5 records a runtime as named or retained with its own rights. Issue 29's drill uses a runtime; it does not bundle one.

## Release boundaries

| Release | Promise | Required milestones |
| --- | --- | --- |
| Developer preview | Resolve, plan, and preserve one exact model reliably. | M0 through M3. |
| Personal vault beta | Restore the sealed revision without the hub, run bounded watches, and qualify the disks those jobs write to. | M4 through M6. |
| Version 1 | A new user can install, schedule, maintain, and recover the utility on all three OSes. | M7 plus all earlier gates. |
| Later | Collections, discovery, agent access, broader artifacts. | M8 onward after version 1 stability. |

No release claims readiness solely because it can download a file.

## Quality of life across user types

The [user experience plan](user-experience.md) defines first-time, power-user, archivist, and independent-custody workflows, with milestone mapping and acceptance drills. Essential setup, explainable plans, actionable recovery, stable automation, and offline ownership are release requirements. Optional dashboards and discovery follow a reliable preservation core.

## M0: Contracts and quality foundation

Deliver versioned config, plan, manifest, job-state, reason-code, and CLI-output specifications. Agree on default rights and file profiles. Define supported architectures/layouts.

Maintain the Rust workspace, pinned toolchain, lockfile, format/lint/test checks, and at least 80% measured line and branch coverage gates. The single CI workflow checks native Rust and documentation on Windows, macOS, and Linux, with separate coverage and dependency checks feeding one aggregate result.

Acceptance:

- Config validation explains invalid limits, unknown fields, and unsupported schema versions.
- Canonical plan identity has stable fixture examples.
- User workflow and fault cases map to test cases.
- CI exercises supported runner OSes without downloading real models.

## M1: Native transfer feasibility

Timebox a technical spike before building the application around an unproven client.

Evaluate the official Rust hub client and native Xet engine. Record exact versions, licenses, features, transitive dependencies, TLS behavior, release targets, and peak cache use.

Demonstrate listing, revision pinning, normal Git files, LFS pointers, expired URL refresh, cancellation, and resume for ranged HTTPS. The first seal uses that path, including when the bytes are stored in Xet and the LFS bridge returns them. A native Xet client is not required to finish M1. Compare one opt-in live plan with reference hub behavior using development tooling only, after the fixture waves, on one small public safetensors file.

Acceptance:

- An ordinary native binary works on Windows, macOS, and Linux without Python or external downloaders.
- Interrupted downloads resume without mixing revisions or duplicating the entire payload.
- Workspace use and bandwidth overrun bounds are measured.
- A rejected client is replaced or adapted in Rust; a Python runtime is not a fallback.

Output is a recorded decision and fixture-backed adapter prototype. Keep this spike isolated from the future catalog.

## M2: Local vault and inspectable plans

Implement init, doctor, volume add/list, watch add/list/remove, plan, decide, and status.

Deliver local SQLite schema, kernel-backed writer ownership, versioned config, volume identity, source resolution, license evidence capture, and dependency-aware file selection.

Acceptance:

- Empty setup performs no source scan or download.
- A new user produces a plan for one explicit repository.
- Plans show included/excluded files, costs, evidence, blockers, and placement.
- Changes to approved identity or policy require another decision.
- Unknown license text and incomplete inventories cannot auto-approve.
- Status and doctor without source checks operate offline.
- A watch entry records intent. It does not resolve, fetch, or approve. Fetching a watch is M5.

## M3: Seal and recover one revision

Implement staged transfer, exact hash interpretation, all-file SHA-256, manifest publication, reservation reconciliation, and interrupted-work inspection.

Acceptance:

- All crash points around reservation, file completion, manifest, rename, and catalog commit recover idempotently.
- Corruption, truncated bodies, ignored Range, source changes, and disk exhaustion never produce a seal.
- Concurrent workers cannot duplicate accounting or writes.
- A complete folder remains readable without the program.
- A compatible runtime loads the selected test model offline with an empty external cache.

Use a tiny local HTTP fixture in CI. Live weight downloads remain an opt-in developer drill.

## M4: Replicas, verification, and restoration

Implement full and quick checks, resumable verification sweeps, replica/export, import, repair, and catalog backup/reconstruction for the revision M3 sealed.

Upstream-verified adoption of a local folder that matches a resolved commit is available before this milestone. Local-baseline import, which records a copy without that upstream proof, stays here.

Acceptance:

- A corrupted file is found by a full sweep.
- Replica restoration succeeds with the hub unreachable.
- After simulated catalog loss, manifests rebuild sealed inventory and replica locations.
- Conflicting manifests and local-baseline imports retain accurate provenance.
- Interrupted replica writes never count as healthy.
- Backup restore does not silently transfer credentials or approval authority.

This milestone precedes unattended watches and discovery. Preservation without a way to rebuild the sealed revision is an incomplete product. A cache, a branch name, or a second URL is not this milestone.

## M5: Watches and bounded unattended jobs

Start this milestone after M4 has restored the sealed revision with the hub unreachable.

Implement watch changes, bounded automatic approval rules, period accounting, rate limits, bandwidth limits, retries, pauses, and local reports. A watch entry that only records intent is M2 and still does not fetch.

`watch` is that fetching pass. It does not call `decide`, it does not set `transfer_authorized`, and `workspace_bytes` stays null. The period cap is `max_transfer_bytes_per_period` for the UTC week, not a measured bandwidth rate. A pause refuses the fetch when that ceiling would be exceeded. A retry is the existing fetch reservation. The operator invokes one pass. `schedule` manages a separate host timer at the configured frequency, daily by default. It runs one `watch` pass. It does not refresh publisher discovery snapshots.

Acceptance:

- Repeated runs are idempotent.
- Upstream updates create new plans and preserve older revisions.
- Source deletion leaves the local archive untouched.
- Partial scans and access failures are reported distinctly.
- Reservations survive reboot and period rollover without duplication.
- No watch expands outside its approval bounds.

## M6: Volumes and platform qualification

Exercise removable drives, large files, changing drive letters, missing mounts, read-only media, permission failures, and network-share interruptions.

Acceptance:

- Missing volume identity never redirects writes onto an unintended disk.
- A full volume accepts no new job exceeding available space.
- One complete bundle remains on one volume.
- NTFS, APFS, and ext4 drills pass; SMB/NFS payload support is tested with one writer.
- Unsupported filesystems, case collisions, and path escapes fail before payload writes.
- HDD transfer behavior is measured and bounded.

Wave 8 records the filesystem on `status` and refuses an unsupported or read-only filesystem before a catalog, checkpoint, or payload write. ext4, APFS, and NTFS are the baseline. btrfs, xfs, tmpfs, and zfs remain usable local filesystems, so a development machine and the temporary-directory suite are not blocked. NFS and SMB are payload-only in that policy. The allowance and the catalog refusal are tested with an injected type, because this tree did not mount a share. FAT and exFAT are refused. Case collisions and path escapes already fail in validation before a write. A full volume still returns `insufficient_space`. One bundle still stays on one volume, and a missing or substituted disk still receives no later initialization. HDD cache timing was not measured, so that acceptance line stays open. The personal-vault beta does not claim qualified disks.

Define exactly which NAS CPU/OS combinations can run released binaries. "Linux" does not imply every appliance is supported.

## M7: Version 1 usability and distribution

Package Windows x64, macOS on Apple silicon (M1 or newer), and Linux x64/ARM64 binaries. Linux libc baseline and any musl variant are explicit. Platform artifacts are smoke-tested on their architecture before being labeled supported.

Implement schedule preview/install/remove for Task Scheduler, launchd, and systemd timers. Quote paths and preserve the configured identity. Installation is user-requested; scans do not silently install jobs.

`schedule preview` renders that user timer at the configured check frequency, daily by default. Its command is one `watch` pass with the absolute config path and the absolute stage path. `schedule install` writes the unit and enables that timer only when the operator passes the preview digest. `schedule remove` disables and deletes that timer only. Paths with spaces, quotes, and XML metacharacters are quoted in the unit. One timer name is used per user, so a second install replaces it. systemd and Task Scheduler fire Monday 00:05 UTC. launchd converts Monday 02:05 UTC to the machine's local weekday, hour, and minute at preview/install time so the trigger lands inside Monday UTC across +-1 hour DST transitions, and the byte ceiling remains the UTC week. systemd `TimeoutStartSec` and the task execution limit are 12 hours. launchd sets no process limit. CI checks the rendered text and an injected host runner. It does not call `systemctl`, `launchctl`, or `schtasks`, and it does not enable a live timer. Approval stays manual per review, and `workspace_bytes` stays null.

Opening a catalog at schema 1 through 10 moves it to schema 11 and keeps the rows that schema stored. A file on the volume is not rewritten. Clean-machine setup, the ten-minute planning drill, stable release checksums and provenance, and a manual offline recovery drill on each OS remain open. The existing installer scripts still do not schedule a job.

Acceptance:

- Clean-machine setup requires only the native binary and OS facilities.
- New-user setup achieves the product's ten-minute planning target.
- Upgrade preserves bundles and tests catalog migrations from every supported prior schema.
- Releases include checksums, dependency/license inventory, reproducible build instructions, and verified artifact provenance.
- Lint, tests, coverage, and release CI pass.
- A manual offline recovery drill is recorded on each OS.
- No telemetry, background update check, or account is required.

## M8: Collections and optional discovery

Deliver inspectable collection data, previewed imports, paginated discovery, deterministic worry ranking, and lineage-aware duplicate handling.

Implement the [archival policy contract](archive-policy.md): original-required/preferred/selected-derivative modes, category coverage and byte budgets, attributed evaluation snapshots, stable portfolio selection, and capacity deferral. Unsupported modalities stay visible until their adapters establish complete dependencies. Source or ranking changes never silently replace or prune existing copies. The offline kit report lists slots and pinned sizes. It does not select a portfolio, reserve bytes, or satisfy this milestone.

Acceptance: discovery cannot bypass the planner, rights gate, approval bounds, or dependency requirements. Explicitly selected variants remain preservable.

An optional local ranker comes only after deterministic selection is useful. No mandatory server or model dependency is introduced.

The current collection commands cover narrower steps.

- `collection preview` parses a schema-1 file offline. It normalizes Hub URLs and rejects unknown fields or repeated entries. Representation, evaluation, provenance and declared-base claims stay unapplied.
- `collection store` saves the parsed list in the catalog. `list`, `show`, `export`, `diff` and `select` inspect or reproduce those entries. Replacing or removing a stored list leaves archived revisions in place.
- `collection custody` matches the exact repository and revision text to catalog records. It reports measured totals when manifest values agree and shows why a copy is protected. It never verifies payloads or retires a copy.
- `discover` filters the reviewed source catalog. The separate [publisher scan workflow](contracts.md#bounded-paginated-hugging-face-discovery) gathers untrusted candidates. Neither command ranks entries or approves transfers.

## M9: Optional interfaces

Read-only stdio MCP (`modelprepper mcp`, 13 read-only tools) and keyboard-first read-only TUI (`modelprepper tui`) landed through the stable application layer; reviewed write paths remain open pending confirmation parity. Queued work persists independently of chat sessions. Test malicious metadata and insufficient authorization.

The [desktop workspace](desktop.md) uses native Rust and the same vault library as the CLI. A web wrapper, remote HTTP control and a required background server are outside the desktop plan.

## M10: Broader preservation

Use the [model source catalog](model-sources.md) and its data-only registry to prioritize second-hub, official-release, NGC/Kaggle, modality-specific, and mirror-recovery investigations. Candidate entries do not enable network access or imply qualified adapters.

Evaluate another model source, selected datasets, software releases, and platform-specific runtime kits independently.

Each adapter must establish immutable identity, rights evidence, complete file inventory, bounded transfer, manifests, recovery, and verification. Ship one type at a time. The first release never waits for a universal archive abstraction.

## Deferred optimizations

Cross-revision deduplication, delta reconstruction, object storage, peer distribution, signatures for shared collections, and retention automation require separate decisions and acceptance tests.

Never sacrifice self-contained folders, recoverability, or user control to optimize throughput.

Dependencies, risks, and acceptance evidence are kept beside each milestone. A failed gate delays that milestone rather than being renamed success.
