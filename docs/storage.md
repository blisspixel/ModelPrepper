# Storage

For an optional off-site copy, see [encrypted archive export](optional-archive.md). No cloud account or second disk is required.

## Privacy on disk

Use encrypted storage for the catalog, the downloads folder, every models disk and each backup. ModelPrepper works with ordinary mounted files and never needs encryption keys. Check the protection of external drives separately. Keep recovery keys somewhere you can reach without the computer or an internet connection. See [FileVault on macOS](https://support.apple.com/guide/mac-help/mh11785/mac), [BitLocker on Windows](https://support.microsoft.com/en-us/windows/bitlocker-drive-encryption-76b92ac9-1040-48d6-9f5f-d14b3c5fa178) and [disk encryption on Ubuntu](https://documentation.ubuntu.com/security/security-features/storage/encryption-full-disk/).

Run `settings` and `status` locally to identify the paths and attached disks. Both work offline. Treat the output as private. Even a model you decided against can appear in a saved review.

| Location | What may remain |
| --- | --- |
| [Configuration file](contracts.md#implemented-configuration) | Watched repositories, selected files, storage paths and an optional proxy address. |
| Catalog directory | SQLite database and sidecars, saved reviews, decisions, custody records, upstream events and stored collections. The writer lock belongs here too. |
| Downloads folder and volume staging areas | Partial bytes, checkpoints, reservations and adoption journals. Check any explicit `--stage` path as well. |
| Models disks and replicas | Identity markers, model files, licenses and bundle metadata. A catalog backup does not include those payloads. |
| Other locations you chose | Catalog snapshots, collection exports, original source folders, redirected output and runtime recipes. Also check shell history, terminal scrollback, OS job logs, filesystem snapshots and host backups. |

To retire an entire private test vault, first remove its schedule if you installed one, stop any separate service and wait for writers to exit. Check for shared directories and verify a restore of anything you want to keep. Removing the catalog loses saved reviews and grants. A local adoption without a recovery bundle cannot be rebuilt from the primary folder alone.

Remove only that vault's dedicated files and directories, including its configuration, closed catalog and sidecars, staging data and any copies you deliberately want to discard. Review snapshots and exports separately. Removing the executable leaves these files in place. Ordinary deletion does not guarantee erasure on flash storage or in snapshots. For media disposal, follow the device and operating system guidance and [NIST media sanitization guidance](https://csrc.nist.gov/pubs/sp/800/88/r2/final). ModelPrepper has no secure wipe command.

## Paths and authority

The active SQLite catalog lives on a local filesystem of the single writer host. A NAS can run the binary with its catalog on local storage and its bulk dataset as a volume. A desktop can keep its catalog local and write weights to SMB/NFS.

Do not place the active WAL database on a mounted network share. [SQLite documents this limitation](https://www.sqlite.org/wal.html). Use its [backup API](https://www.sqlite.org/backup.html) for consistent database backups rather than copying only a live database file.

Implemented on-disk layout (current prototype, catalog schema 12):

```text
catalog/
  catalog.sqlite3
  writer.lock

volume/
  .modelprepper-volume.json
  .modelprepper-adopt/<plan-id>/
  preserved/<org>/<model>/<40-hex-commit>/
    modelprepper-bundle.json          # baseline import or older seal
    <16-hex-selection-id>/            # per-selection layout (fetch / adopt)
      modelprepper-bundle.json        # downloaded seal or replica only
      <verified model and license files>
```

Target long-term layout (planned milestone layout; `manifest.jsonl`, `events.jsonl`, and `README.offline.txt` are not written yet):

```text
catalog/
  config.toml
  catalog.sqlite
  manifest.jsonl
  events.jsonl
  logs/

volume/
  volume.json
  staging/<job-id>/
  revisions/<safe-repo-id>/<commit>/<profile-id>/
    payload/
    modelprepper.json
    source.json
    README.offline.txt
```

The model loader is pointed at payload/. Archival metadata never overwrites files from the source repository.

SQLite is authority for live plans, approvals, jobs, and reservations. Per-bundle manifests are recovery authority for sealed files. manifest.jsonl is a regenerable inventory snapshot, atomically replaced after commits; it is not an append-only ledger. Audit events have separate ids and tolerate an incomplete final export line.

## Volumes

Each volume has a UUID, schema version, optional label, and supported filesystem properties. Adoption must not format a disk or silently claim an unrelated nonempty directory.

Lifecycle is writable, read-only, or retired. Availability is mounted or offline. "Insufficient space" is a current condition rather than a permanent lifecycle state: a drive unable to fit a large bundle may fit a small one.

The default destination is user-selected. Each complete revision resides on one volume. A replica also resides on one volume and must be self-contained.

Use [replica-budget](replica-budget.md) to estimate the payload of first copies. Confirm the destination uses independent storage before relying on it for recovery. A second virtual disk can share the same underlying physical disk.

A missing path never falls back to a plain directory on the system disk. Match volume.json and reject identity mismatch. Reattaching a disk under a new letter binds by volume UUID through an explicit mount/adopt operation.

## Space accounting

Track these separately:

- Final logical payload bytes across all preserved bundles.
- Known occupied bytes, including replicas, staging, and identified runtime caches.
- Pending reserved final bytes.
- Peak additional workspace needed by the selected transfer backend.
- Filesystem free bytes and configured minimum reserve.
- Transfer bytes spent and reserved in the configured UTC period.

Do not assume logical size equals physical allocation. Compression, reflinks, sparse files, and external writes can differ. On Unix, `verify-sealed` reports `allocated_bytes` (`blocks * 512`) alongside logical payload bytes. Actual free-space checks remain mandatory. See [Xet content-addressed deduplication spike](xet-dedup-spike.md) for how future chunk deduplication relates to ordinary full-file bundles.

For a resumed job, admission checks require:

```text
free_now >= remaining_final_bytes + peak_additional_workspace + min_free_bytes
```

Already downloaded partial files are reflected in free_now; do not count them twice. Plans show selected payload and backend workspace bounds. A universal 1.2 multiplier cannot replace measuring Xet/cache behavior.

Use transactional reservations to prevent overcommitting final capacity. Reconcile reservations with disk state after interruption. Recheck free space during downloads because unrelated processes can consume it.

## Transfer budget

The current implemented ledger (`period_charges`) bounds admitted payload bytes once per plan per UTC week touched (reserving only remaining uncommitted checkpoint bytes when a plan retries in a later UTC week); actual wire/response body bytes, retries, and metadata fetches are not yet charged by that ledger. Because the window is a Monday-anchored UTC calendar week, two plans started across the Sunday 23:59:59 / Monday 00:00:00 UTC boundary can each admit up to the weekly ceiling (`2C` across a seven-day span). The scheduled systemd and Task Scheduler timers also cap one run at 12 hours, so a single all-or-nothing file must finish within that window to commit a checkpoint.

Before opening an older catalog, run `modelprepper catalog-backup --config <file> --output <new-file>` with the previous version. A current writable open upgrades supported older catalogs to schema 12. Binaries before v0.23.0 cannot open the upgraded catalog. To [restore the snapshot](headless-linux.md#recover-before-depending-on-the-archive), include an empty `writer.lock` alongside `catalog.sqlite3` in a fresh private directory. Existing charges survive the upgrade. Earlier reads cannot be reconstructed.

`status` shows how much payload the application has read since measurement began in this catalog. The JSON fields are `payload_reads.body_bytes` and `payload_reads.unfinished_attempts`. The catalog groups observations by plan and the UTC week when the run started. Each staging attempt increments a durable pending counter before the request. On return, even on error, one update adds the bytes read and decrements the counter. A crash can leave an unfinished attempt. The total then excludes its unknown bytes, even after a successful retry. An active transfer can also appear unfinished.

This includes discarded partial reads, retries, failed hashes and any extra byte read to detect an oversized body. Redirect and error pages that the reader skips, metadata requests, transport buffering and protocol overhead are outside this count. Use a separate network meter for a metered connection. Rebuilding solely from sealed folders loses this history.

The default period is a UTC calendar week. Configuration specifies the boundary. Reset a period's transfer allowance without forgetting unfinished work or its storage reservation.

Cancellation does not erase partial-byte accounting. Cleanup is explicit. Replica copies consume storage but not a network budget when made locally.

## Concurrency and locks

One writer process per catalog and managed volume. Use kernel-backed host locks, with owner metadata for diagnostics; a leftover lock file alone is not evidence of a live writer.

A local catalog does not protect against another host using a different catalog on the same NAS volume. The supported contract forbids multiple writer hosts. Do not advertise distributed coordination until it is separately implemented and tested.

No database transaction is held while downloading or hashing.

## Recovery

Inspect on-volume manifests into a new catalog. Deduplicate identical bundle identities, identify replica locations, and flag conflicts without changing source files.

Manifests restore sealed inventory and provenance. They do not reconstruct lost watchlists, unexported approvals, transfer history, or all job intent. Back up config and catalog as well.

Staging contains job checkpoints sufficient to offer inspection or adoption after catalog loss. Unknown staging never becomes sealed merely because its directory name resembles a commit.

## Replica and export

Replica operations copy a sealed bundle, rehash the destination, publish its manifest, and only then record a healthy replica. An interrupted replica is incomplete.

Offline export includes the selected bundles, volume identity, sanitized inventory, and use notes. It excludes credentials and machine-specific approval authority.

Imported bytes with no captured source evidence remain local-baseline imports. Matching a known manifest can establish consistency with that captured identity.

Upstream-verified local adoption is narrower and already available. `verify-local` and `adopt` accept a folder only when the files the plan selects match a resolved commit's sizes and upstream hashes, and when that commit's license evidence is matched. Unselected files, such as pickle weights or repository code, are not copied. The catalog records `upstream-verified (local source)`. `import` records a copy that lacks that upstream proof as `local-baseline`. Matching hashes can name the consistent plan. Adoption does not relabel a baseline as upstream-verified, and import does not download from the hub.

A second copy on the same physical disk does not satisfy a separate-media target. Ask the user to label failure domains; filesystem paths alone cannot establish that two disks are independent.

## Offline verification

Run `modelprepper scrub --max-bytes 20GB` to check copies locally. This allowance counts each attempted copy at its declared payload size, including failures. It does not measure physical disk I/O. A large copy that cannot fit receives `deferred_budget`. Smaller copies can still be checked. The report distinguishes `bytes_charged` from `bytes_verified` and counts `deferred_copies` separately from offline ones.

A `partial` result can have `ok: true` when no damage was found among checked copies. Damage takes precedence over partial status. Review individual entries for omissions. Remount offline volumes and run with enough budget for deferred copies, or omit the budget for a complete pass over mounted copies. Repeated small budgets cannot verify an oversized copy.

## Repair and deletion

Prefer a verified replica when repairing corruption. Source repair remains pinned to the original revision. If both are absent, retain the damaged record and report unrecoverable files.

No automatic pruning in version one. Later deletion requires an inspectable plan naming exact bundle ids, volumes, bytes, dependency impact, and remaining replicas. Parent directories outside the adopted volume are never targets.

Migration defaults to verified copy. Source deletion is a separate explicit step. Never combine "move" and deletion before the target is verified.

## Filesystem support

Baseline: NTFS on Windows, APFS on macOS, and ext4 on Linux. btrfs, xfs, tmpfs, and zfs are usable local filesystems and are not that baseline. The catalog and the checkpoint journal stay on a local filesystem. Mounted SMB/NFS are allowed for payload only, with the existing single-writer catalog lock; a live share was not mounted to prove that allowance. FAT and exFAT are refused before a write. A read-only mount is refused before a write. An unknown type is refused.

Reject unsupported path collisions before transfer. All bundles must be readable without symlinks or platform-specific deduplication.

HDD cache and staging behavior has not been measured. Deduplication is a later optimization and must not undermine portable self-contained copies.

## Local traces, disk encryption, and wiping

ModelPrepper keeps no telemetry, remote account state, or hidden background log files. Every local record lives in paths you control:

- **Configuration:** `MODELPREPPER_CONFIG` if set, otherwise `$XDG_CONFIG_HOME/modelprepper/config.toml` (or `~/.config/modelprepper/config.toml`) on Linux, `~/Library/Application Support/ModelPrepper/config.toml` on macOS, and `%APPDATA%\ModelPrepper\config.toml` on Windows.
- **Catalog and lock:** `catalog.sqlite3` (plus SQLite `-wal`/`-shm` sidecars while open) and `writer.lock` inside `catalog_path`. Holds reviews, grants, custody rows, replica records, alerts, protection pins, and `verification_history`.
- **Staging:** `transfer.stage_path` (or `modelprepper-stage` beside the default volume). Holds partial ranged files and checkpoint journals while transfers are unfinished.
- **Volumes:** `.modelprepper-volume.json` and preserved bundle folders under each configured volume path, plus optional `.modelprepper-parity.bin`, `.modelprepper-bundle.sig.json`, and `.modelprepper-protected.json` sidecars.
- **Optional backups and keys:** any path passed to `catalog-backup --output` or `sign keygen --output`. Keep private signing keys (Ed25519, ML-DSA-65, or hybrid; see [post-quantum signing](post-quantum-signing.md)) off shared machines and encrypt catalog snapshots with `--encrypt` when storing them on removable media.

For device-seizure protection, store `catalog_path`, staging, and vault volumes on operating-system full-disk encryption (for example LUKS/dm-crypt on Linux, FileVault on macOS, or BitLocker on Windows). ModelPrepper does not manage or read disk-encryption keys.

To remove all local state cleanly: disable or remove any installed timer (`modelprepper schedule remove`), ensure no `modelprepper` process is running, delete the configuration file, `catalog_path`, staging directory, and any volume directories or standalone backups you no longer want to keep. On SSDs or copy-on-write filesystems, overwriting individual files does not guarantee erasure; rely on full-disk encryption and secure media erase when retiring hardware.
