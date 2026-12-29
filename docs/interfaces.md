# Interfaces

ModelPrepper exposes one shared Rust vault library across the CLI, read-only TUI (`modelprepper tui`), read-only stdio MCP server (`modelprepper mcp`), and the separate `desktop/` GUI workspace. Every interface enforces the same review, approval, disk-identity, and integrity contracts in [contracts.md](contracts.md).

Progress lines go to stderr when stderr is a terminal so stdout stays parseable for `--json` or `--pretty`. Scheduled and non-interactive commands never prompt; undecided reviews remain `pending`. Commands return explicit exit codes (`0` for success or expected no-work, `1` for application failures, `2` for argument errors). JSON error envelopes include `code`, `message`, `retry` (`transient`, `needs_owner`, or `permanent`), `next`, and optional `retry_after_seconds`; every emitted code is listed in [error-codes.md](error-codes.md).

## Implemented CLI commands

These tables describe current source builds. The v0.28.0 prerelease supports basic `discover-hub` snapshots. Chronological comparisons, `discovery-refresh`, `discovery-history`, `discovery-monitor`, `discovery-inbox`, `compare-inventories`, `locate-weights`, `recovery-candidates`, `recovery-evidence` and `replica-budget` require a newer [source build](../README.md#install-and-build). See [how to track new releases and moved files](../README.md#track-new-releases-and-moved-files).

### Setup and vault inspection

For a report that refuses migrations and skips registration, use `--inspect-only` with `brief`, `status`, `cluster`, `alerts` or `settings` on a current source build. For example, `modelprepper brief --inspect-only --json` reports counts without model names. Use `add publisher/model --inspect-only` to preview a named model offline. The flag rejects `settings set` and `settings preset`.

| Command | Behavior | Source network |
| --- | --- | --- |
| `setup` | Preview or create a validated config, catalog, and empty primary disk (`--yes` required to write). Never approves downloads or starts timers. | No |
| `config init` / `config check` | Write an exclusive config file or validate paths, quotas, and policy limits offline. | No |
| `init` | Initialize the SQLite catalog and adopt configured storage directories. | No |
| `add-volume` | Preview and register an existing empty backup folder on another disk (`--confirm DIGEST` required). | No |
| `status` | Report catalog overview, disk states, preserved copies, replicas, protected pins, and saved events. Use `--inspect-only` to skip registration and refuse catalog migrations. | No |
| `brief` | Print a path-free, model-free summary of disk state, pending reviews, and open alerts. | No |
| `cluster` | Summarize offline capability stacks, replica coverage, tool links, verification status, and missing declared bases. | No |
| `explain` | Preview or send (`--send-local`) counts and disk readiness to a trusted loopback Ollama server only. | No hub access |
| `alerts` | Read unresolved publisher access changes from the local catalog (`--fail-on-open` exits nonzero on open alerts). | No |
| `settings` / `settings set` / `settings preset prepared` | Inspect or update `quota`, `keep-free`, `weekly-cap`, `downloads-folder`, `check-frequency`, `download-window`, `retention`, `keep-revisions` and `stash-cap`, or apply the prepared preset. | No |
| `catalog-backup` / `catalog-restore` | Export a standalone SQLite snapshot (optional `--encrypt` `MPENC001` via `--passphrase-file`/`--passphrase-env`) or restore one into a missing catalog directory. | No |
| `update` | Explicitly check GitHub Releases or download and verify an archive against `SHA256SUMS` / `SHA512SUMS` (`update --check` or `--yes`). | GitHub Releases |
| `languages` | Inspect the compiled offline notice catalog across 50 languages. | No |
| `tui` | Keyboard-first read-only interactive terminal view (opens an existing catalog read-only without running migrations). | No |
| `mcp` | Expose [13 read-only inspection tools](#mcp) over JSON-RPC 2.0 stdio. | No |

### Source reviews and approvals

| Command | Behavior | Source network |
| --- | --- | --- |
| `lineup` | Compare candidate hardware memory/storage fit against a starter lineup offline. | No |
| `add` | Offline destination preview (`add <repo>`), dated starter list (`add --starter`), hardware-tiered capability packs (`add --packs`), or online metadata and license capture (`--review`). | With `--review` |
| `resolve` | Resolve a public Hugging Face branch/tag/commit to an immutable commit hash and inspect license evidence. | Yes |
| `propose` | Save an immutable `SourceReview` and `Proposal` in the catalog (pending your explicit decision). | Yes |
| `proposals list` / `proposals show` | Page through saved reviews or inspect one 64-hex `plan_id` offline. | No |
| `decide` | Record `--decision approve` (binding selection, bounds, disk, and policy) or `reject` on a saved plan. | No |
| `discover-hub` | Request a [bounded publisher snapshot](contracts.md#bounded-paginated-hugging-face-discovery) (default 20, up to 100 rows per page and five pages) or replay a saved one. [Compare schema-2 snapshots](contracts.md#compare-discovery-snapshots) with `--previous` for the same query, limits and chronological order (`--sort created` or `--sort modified`). | Except with `--from-snapshot` |
| `compare-inventories` | [Compare two complete inventories or saved resolution reports](contracts.md#compare-pinned-inventories) by path and reported identity. Use `--select` to check a GGUF variant and its split siblings while retaining the full comparison. No local byte verification. | No |
| `locate-weights` | [Find possible replacement files](contracts.md#locate-weights-across-saved-inventories) across 1 to 64 `--candidate` inventories or saved resolution reports using a `--reference`. Matches reported SHA-256 and size for weights by default or projectors with `--role projector`. No access check or transfer grant. | No |
| `recovery-candidates` | [Compare multiple references and candidate pins](recovery-candidates.md) for matching weight and projector metadata. | No |
| `recovery-evidence` | [Bind saved access observations](recovery-evidence.md) to one reference and candidate. Review conflicting identities, missing observations and terms separately. | No |
| `discovery-history` | [Trace gaps, returns and changes](contracts.md#discovery-history) across 2 to 32 matching sets of saved author scans. Repeat `--scan-dir DIR` oldest first. The combined limit is 64,000 rows. | No |
| `discovery-monitor` | [Report the latest changes](contracts.md#discovery-monitor) across saved scan directories. Add `--config` for catalog matches. Alert on any change, new access restrictions, changes on recorded repositories or partial scans. | No |
| `discovery-inbox` | [Match chronological scans](contracts.md#discovery-inbox) from repeated `--snapshot` or one `--scan-dir` against reviews and recorded copies by repository and commit in an initialized catalog. The 20,000-row limit applies before `--since` filtering. Unknown dates stay visible. Narrow grouped entries with `--pipeline-tag`, `--untagged`, `--unrecorded`, `--known-repos` and `--reviewable`. | No |
| `discovery-refresh` | [Preview 1 to 64 saved author scans](contracts.md#refresh-publisher-scans) offline. Repeat them with `--check --output DIR` to save snapshots and comparisons in a new directory. Add [`--monitor`](contracts.md#monitor-a-refresh-in-one-pass) for combined alerts. Page caps mark scans partial. A request failure stops the batch. | With `--check` |
| `scout` | Preview one pinned weight URL or `--replay` a saved report offline. `--check` requests metadata without following the download redirect. | With `--check` |
| `news-check` | Bounded offline reader for local JSON Feed 1.1, RSS 2.0, and Atom files (1 MiB / 200-item cap; DTD/XXE refused). | No |

### Local copies, custody, recovery, and readiness

| Command | Behavior | Source network |
| --- | --- | --- |
| `verify-local` | Verify an existing local folder against a saved review (`--config FILE --plan ID`) offline, or against `--repo` online. | With `--repo` only |
| `adopt` | Copy or move only the files in the frozen matched set into custody as `upstream-verified (local source)` without granting download rights (optional `--dedup` reuses identical same-volume verified files via `std::io::copy`). | No |
| `fetch` | Download and verify one approved plan in resumable ranged segments and seal it into custody. | Yes |
| `verify-sealed` | Hash every file of a sealed custody copy or `--volume` replica and compare against bundle manifests (ignores directory symlinks). | No |
| `inspect-gguf` | Bounded offline GGUF v3 header and tensor-range inspector with optional `--template-sha256` comparison. | No |
| `inspect-safetensors` | Static offline Safetensors header, dtype/offset, overlap, and trailing-byte auditor plus Jinja2 chat-template and bidi linter. | No |
| `scrub` | I/O-budgeted offline fixity check recording `verification_history` timestamps without deleting damaged files. | No |
| `repair` | Repair custody from a verified replica (`--from-replica`) or a replica from custody (`--to-replica`). Each file is replaced atomically. | No |
| `parity` | `create`, `verify`, and `repair` pure-Rust Reed-Solomon parity sidecars (`.modelprepper-parity.bin`) for single-drive recovery without modifying bundles. | No |
| `sign` | `keygen`, `bundle`, `verify`, `drill` for offline owner signing with Ed25519, [ML-DSA-65 or hybrid keys](post-quantum-signing.md), plus `inspect-oms` for bounded offline OMS/Sigstore envelope inspection. | No |
| `view-export` | Export a read-only CoW-friendly runtime view (`modelprepper-view.json`) outside managed vault volumes. | No |
| `runner` | Print quoted runtime commands and isolation guidance for a sealed copy. Runs no model and leaves the files untouched. | No |
| `readiness` | Check a local recipe and report missing files or repair steps. Any drill note records prior evidence. This check never runs a model. | No |
| `runtime-release` | `preview` or `inspect` metadata for one pinned GitHub Releases runtime tag (offline snapshot or single live tag query; never downloads assets). | Live inspect only |
| `export-bagit` | Offline RFC 8493 BagIt v1.0 exporter writing SHA-256 and SHA-512 payload and tag manifests. | No |
| `verify-bagit` | Offline RFC 8493 BagIt v1.0 verifier checking tag manifests, payload manifests, symlinks, stray files, and `Payload-Oxum`. | No |
| `import-bagit` | Verify an RFC 8493 BagIt v1.0 directory offline and import it strictly as `local-baseline`. | No |
| `vault-diff` | Read-only offline comparison of two saved status snapshots by plan, repo, revision, and provenance. | No |
| `replica-budget` | [Estimate the payload](replica-budget.md) for originals without a recorded replica. Supply `--available-bytes` to check usable capacity. | No |
| `replica` | Copy and rehash one verified custody revision onto another mounted vault disk. | No |
| `rebuild` | Reconstruct custody and replica rows offline from `modelprepper-bundle.json` manifests into a missing catalog. | No |
| `import` | Copy an unverified local folder as `local-baseline` without upstream provenance claims. | No |
| `local list` | Inspect local Ollama manifest stores offline and match digests against recorded custody rows when `--config` is passed. | No |
| `keep-tools` / `restore-tools` / `tool-guide` | Save curated local runtime folders as data with explicit confirmation previews, or inspect offline starter tool guides. | No |
| `link-tools` / `tool-links` | Save or verify explicit links between a preserved model plan and a saved tool set without running anything. | No |
| `protect` / `protected` / `retention-preview` | Pin or unpin exact revisions in the protected stash, list protected copies, or dry-run retention pools (never deletes files). | No |
| `verify-locator` | Inspect a recovery `--manifest` or multi-locator `--index`. Supply `--plan` to compare against a saved review. Without it, results remain mirror candidates. | No |

### Offline planning, collections, watches, and scheduling

| Command | Behavior | Source network |
| --- | --- | --- |
| `plan` / `budget` / `kit` | Preview a synthetic or saved inventory, check deduplicated physical totals against ceilings, and inspect declared kit slots offline. | No |
| `collection` | `preview`, `store`, `list`, `show`, `remove`, `custody`, `select`, `export`, and `diff` for operator TOML lists; never resolves, ranks, downloads, or retires copies. | No |
| `discover` | Search the embedded reviewed source catalog by explicit `role`, `status`, or `id` in catalog order (no ranking). | No |
| `watch` | Run one bounded pass across configured `[[watches]]` entries, recording access alerts and fetching only inside valid grants and weekly caps. | Yes |
| `schedule` | `preview`, `install --preview DIGEST`, `remove`, `status`, `pause`, `resume`, and `system-health` for host timers (systemd, launchd, Task Scheduler). | No |

## Configuration

The current validator accepts the documented fields in [examples/config.toml](../examples/config.toml). Implemented file profiles are `publisher-safetensors-v1` and `selected-gguf-v1`, and both `include_repo_code` and `include_gguf` must remain false. Name individual GGUF files in the selection. Individual `[[watches]]` entries can also name their own `profile` and `select` list.

Public publisher requests are anonymous. Volumes identify themselves by their persisted marker UUID.

Configure watches in TOML. Run `repair` explicitly for damaged copies. Retention remains preview-only. See the [roadmap](roadmap.md) for planned work.

## Collections and discovery

`collection preview` validates and lists explicit schema-1 TOML entries without contacting publishers, resolving revisions, or mutating the catalog. `collection store`, `show`, `list`, `remove`, `export`, and `diff` manage named lists in the catalog. Removing a list leaves archived revisions untouched.

`collection custody` matches stored entries against custody rows by exact `repo_id` and revision text (labeling 40-hex lowercase commits `commit` and other strings `name`), sums `measured_bytes` only when manifests agree, charges a category ceiling only when every entry naming that category has `measured_bytes`, counts replica rows and declared base dependents, and explains why retirement remains blocked. `discover` searches only the embedded reviewed source catalog in catalog order without ranking. `discover-hub` queries Hugging Face explicitly without ranking or granting transfers.

## Scheduling

`schedule preview` renders the exact command, absolute config and stage paths, working directory, timezone, and removal command for one `watch` pass without modifying host files. `schedule install` writes and enables the host timer only when `--preview` matches that digest. `schedule remove` removes only the ModelPrepper timer.

The [check timer](getting-started.md#check-timer) runs `watch` daily by default. `settings set check-frequency` also accepts `hourly`, `6h` and `weekly`. Publisher discovery refreshes are separate manual actions. Transfer caps stay bound to the configured UTC week. Automated CI exercises injected host runners and does not enable live timers.

## MCP

`modelprepper mcp` implements a bounded, read-only JSON-RPC 2.0 server over stdio with 13 inspection tools (`vault_status`, `vault_brief`, `vault_cluster`, `vault_alerts`, `vault_settings`, `vault_protected`, `vault_tool_links`, `vault_retention_preview`, `vault_replica_budget`, `vault_runner_handoff`, `starter_list`, `tool_guide`, and `catalog_languages`).

- Clients cannot approve plans, download files, mutate config, install timers, or spawn untracked child processes.
- Malformed requests, invalid IDs, unknown params, and invalid inputs (including zero-revision retention requests) fail cleanly with JSON-RPC errors.
- Write-capable MCP tools and authenticated remote HTTP transports remain deferred in [roadmap.md](roadmap.md#m9-optional-interfaces).

## Agent package

[plugins/modelprepper](../plugins/modelprepper/plugin.json) packages workspace skills and usage instructions for external hosts. See [agent skills](agent-skills.md) for current scope and safety rules.
