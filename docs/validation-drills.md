# Validation drills

## Removable volume simulation

On December 17, 2026, an Ubuntu 26.04.1 x86_64 VM ran the local 0.17.0 release build
with SHA-256 `b652e0b8b7d55e174f9c13f0bedfd091d5fe91c0695a347fbcf8d889ea393779`.
The test used temporary ext4 folders and private bind mounts. The application ran
as an unprivileged account with a separate test catalog.

1. Initialize a test volume through a bind mount and check for `mounted`.
2. Unmount it. Status reported `identity_missing`. An offline add preview
   returned `volume_unavailable` and left the underlying mount folder empty.
3. Mount an empty folder and repeat. Then mount a second initialized test vault
   at the same path. The latter reported `identity_mismatch`. Both previews
   refused the volume and the second vault's file checksums stayed unchanged.
4. Remount the original. Status returned to `mounted` and the offline preview
   succeeded without publisher contact or transfer authorization.

These checks simulate path reuse between operations. Physical unplug during
writes, independent media, Windows drive letters and macOS remounts still need drills.

## Workspace overlap

On December 4, 2026, a Windows probe of the interrupted-publication fixture at
`733eb69` counted logical file lengths just before the destination rename. The
selected payload was 1,093 bytes. The stage retained 43,240 bytes, the
destination held 3,188 bytes, and the reservation file held 267 bytes. The
three areas coexisted at 46,695 logical bytes. The fixture passed and the
temporary probe was removed.

The snapshot excludes the main catalog and filesystem metadata. For the next
measurement, sample both roots before staging, after checkpointing, before
rename and after catalog commit. Record logical size, file allocation and
caller-visible free space separately. On Windows,
[FILE_STANDARD_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_standard_info)
reports logical end of file and allocation as separate values.
[GetDiskFreeSpaceEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdiskfreespaceexa)
reports available space for the caller. Repeat with stage and destination on
the same volume and on separate volumes. The observed snapshot leaves
`workspace_bytes` unknown.

### Repeat the Linux staging and publication drill

```sh
cargo test --locked --lib workspace_lifecycle -- --nocapture
MODELPREPPER_TEST_STAGE_PARENT=/dev/shm cargo test --locked --lib workspace_lifecycle -- --nocapture
```

The first run uses the same filesystem. The second also creates a temporary staging directory on another filesystem. Substitute a writable directory on a distinct mount if the normal temporary folder is already on that device. The test checks the devices and refuses a mislabeled split run. It uses five-file and seven-file fixtures on loopback. No publisher, installed timer or live vault is involved.

Each sample counts logical length and allocated blocks of regular files under staging, destination and catalog separately. The destination includes the volume marker. The test reads caller-visible free space once per filesystem. These are snapshots at boundaries. Filesystem metadata, transient writes between samples, sparse or compressed payloads, competing writers and power loss require separate qualification.

The local btrfs run and a repeat with a tmpfs stage and btrfs destination produced the following observations for a 1,093-byte payload. Each pair is logical bytes / allocated bytes. The catalog measured 139,264 / 139,264 throughout. The fixture stages directly, then retries publication across two interruption boundaries. It does not exercise network reservation writes in the normal fetch loop.

| Sample | Stage | Destination |
| --- | --- | --- |
| Baseline | 0 / 0 | 139 / 4,096 |
| Stage created | 42,147 / 45,056 | 139 / 4,096 |
| All five checkpoints | 43,240 / 65,536 | 139 / 4,096 |
| Before rename and after rename | 43,240 / 65,536 | 4,334 / 32,768 |
| Catalog committed | 43,240 / 65,536 | 4,067 / 28,672 |
| Recovery finished | 0 / 0 | 4,067 / 28,672 |

The shared filesystem reported the same caller-visible free space before and after rename. The separate tmpfs stage returned to its initial free space after cleanup. Do not infer file allocation from changes in free space. The release gate for a conservative workspace bound remains open.

### Reopening a sharded transfer

On the same two layouts, the seven-file fixture selected 132,284 bytes including an index and two synthetic shards (65,537 and 65,567 bytes). Both runs measured the following logical / allocated bytes. The catalog measured 147,456 / 147,456. The test closed and reopened the revision after the first 65,536 bytes of each shard and checked the remaining payload at every checkpoint.

| Sample | Stage | Destination |
| --- | --- | --- |
| Stage created | 58,961 / 61,440 | 139 / 4,096 |
| First reopen | 125,576 / 139,264 | 139 / 4,096 |
| Second reopen | 191,113 / 208,896 | 139 / 4,096 |
| All seven files | 191,245 / 221,184 | 139 / 4,096 |
| Before rename and after repair and rename | 191,245 / 221,184 | 136,479 / 172,032 |
| Catalog committed | 191,245 / 221,184 | 136,210 / 167,936 |
| Recovery finished | 0 / 0 | 136,210 / 167,936 |

Before rename the test replaced the second destination shard with equal-length zeroes. The remaining copy cost rose from zero to 65,567 bytes. The reservation check rejected one byte below that amount plus the free-space floor and accepted the exact threshold. Retry repaired the copy and recovery left one custody record. These synthetic files exercise byte custody only. They provide no model execution evidence.

## Abrupt transfer termination

Recorded October 1, 2026. These observations supplement automated coverage. They do not qualify production downloads, every filesystem, or hardware power-loss recovery.

The native Rust suite starts a separate worker process with an exclusively locked staging file and a synced checkpoint. The parent forcibly terminates it at two boundaries:

| Boundary | Observed result |
| --- | --- |
| During a real local HTTP body read, after one uncommitted byte is appended | The OS releases the worker's file lock. Recovery discards that byte and retains the committed prefix. |
| After the next complete segment is synced, before its checkpoint is saved | Recovery discards the unjournaled segment even though its bytes were correct. |

Both cases resume through a local HTTP fixture and verify the exact upstream hash. Worker readiness is explicitly signaled, file length is observed before termination, timeouts are bounded, and a cleanup guard kills and reaps workers on failure. The child helper does no work during ordinary test execution unless explicitly invoked with the test's private environment.

Run this drill with:

```text
cargo test --locked terminated_transfer_process -- --nocapture
```

Native CI repeats it on Windows, macOS, and Linux. These tests qualify the transfer primitive's process-interruption boundary. They do not test transactional job accounting, directory durability, hard disk cache loss, or hardware power failure.

## Installer failure expansion

Offline native installer fixtures now cover truncated archives, an install-directory collision with unrelated user data, and an entry larger than 128 MiB, in addition to checksum, version, path, link, extra-entry, upgrade, and exclusive packaging cases.

The oversized-entry drill exposed a shell-installer gap: the Windows installer rejected it, but the shell installer accepted it. A local Git shell fixture reproduced acceptance using the previously committed script and rejection using the fixed script. This is shell behavior evidence, not native Linux qualification.

The shell installer now limits each extracted entry to 128 MiB plus one detection byte before rejecting oversized output. It preserves tar listing and extraction failures, rejects the archive before executing its binary or writing the installation, and uses no new product runtime. Streaming output avoids relying on platform-specific archive listing columns. Native Linux and macOS installer fixtures exercise the fix in CI.

## Local NTFS vault

A dedicated empty test directory on a fixed NTFS H: volume was initialized with a 500,000,000,000-byte storage quota and a 50,000,000,000-byte free-space reserve. Its local configuration and catalog are excluded from Git; the catalog is outside the build directory. These notes are not the wave 8 filesystem qualification. That wave classifies the runner's own temporary directory and does not treat this renamed directory as a network share, a filled disk, or an HDD timing measurement.

Observed live checks:

- Three separate native initialization processes preserve vault and volume identity.
- Temporarily renaming the empty test directory makes status and repeated initialization report the volume offline with no available-byte value. Initialization does not recreate the missing directory.
- Source proposal rejects that offline destination before source inspection.
- Temporarily substituting the marker's volume UUID makes status and initialization report an identity mismatch. Source proposal rejects the destination.
- Restoring the exact marker bytes restores mounted status and the original identity.
- Holding a competing OS file lock makes the native CLI reject the writer. Releasing the lock restores access.
- SQLite integrity and foreign-key checks pass; the catalog retains schema version 2.

The mount simulation renames a directory, not the drive. This is not a physical disconnect, network-share, filled-disk, or 500 GB payload drill. Quota configuration is not evidence that future integrated transfer accounting enforces the quota.

## Live pinned source review

The native CLI inspected Qwen/Qwen2.5-0.5B-Instruct at commit 7ae557604adf67be50417f59c2c2f167def9a775 against the mounted test vault. License evidence matched; the selected inventory reported 999,602,607 payload bytes. Only metadata and bounded evidence files were fetched.

Approval was rejected by the unqualified-transfer gate and left the review pending. An explicit rejection persisted across native process restarts. Repeating resolution retained the same review identity and final rejection. Transfer authorization remained false throughout, and no model payload was downloaded.

This checks the live metadata adapter and durable decision boundary. It does not establish runnable model completeness or offline loading. See [implementation-status.md](implementation-status.md), [staged-recovery.md](staged-recovery.md), and [quality.md](quality.md).

## Offline task and restore

This is the procedure for [issue 29](https://github.com/blisspixel/ModelPrepper/issues/29). It requires a retained, permitted model and a separately identified runtime. The small files in `examples/readiness` exercise preflight only.

1. Pick one exact task and a checkable success criterion before the run. Record model commit, representation, selected shard hashes, template and processor, recipe digest, runtime origin/build/hash, OS, architecture, drivers and hardware. Retain licenses and notices for the model and runtime separately. List every dependency that is only named or remote. Keep secrets and private paths out of shared evidence.
2. On a clean destination, restore the files and the applicable runtime packages from retained media. Disconnect the guest's network interfaces or enforce a verified outbound block for the entire runtime and its child processes. Record the isolation method, routes, and the result of a connectivity check. Start with a new empty home and empty runtime, model and package caches. Record paths and contents before launch. Disable shared host caches. A library's offline environment flag alone does not establish isolation.
3. Run `modelprepper readiness --recipe "$recipe" --path "$restored" --json` and save its output. When the runtime is restored separately, pass `--runtime-root "$runtime_kit"` to check its declared relative artifact there. Review rights, dependencies, unverified large files and current disk state. Use `--full-hash` when ready to read every declared retained file, including the runtime. Run the reviewed local runtime manually with the exact retained files and remote repository code disabled. Capture command, versions, exit status, task input and output, a UTC timestamp, and outbound attempts (or "not measured"). Loading and performing the selected task are separate observations.
4. Repeat the task on a freshly restored destination with the original catalog unavailable, publisher unreachable and caches empty again. For a bundle-bearing copy use retained config and markers, rebuild to a fresh catalog, inspect conflicts/damage/offline volumes and hash the recovered plan. A verified local adoption can be restored from its portable replica. If no replica was created, recover the primary payload and its consistent catalog backup together. Identify the medium used on each pass.
5. Record both results. A missing shard, tokenizer, runtime library, failed isolation check, unplanned cache hit, failed load or unusable task output needs the failing stage and diagnostic. Record incomplete controls as inconclusive. Keep corrections and reruns as new observations. Describe which exact model files, runtime version, environment and task the result covers. Keep retained kit contents, checksum list, missing prerequisites and plain-text restore steps beside the evidence.

Use the [version 2 drill observation](preservation.md#recording-a-prior-task) for the date, runtime source and license, task, isolation method, outbound observations and log hash. Retain the detailed log separately. After copying or restoring it, pass its path to `readiness --evidence-log` to compare it with the version 2 digest. Record the check separately for each run. A subsequent readiness report may quote an applicable prior result. Each new capability or environment needs its own observed run.

### December 2026 recovery observations

Two separate drills used the published v0.17.0 Linux x64 CLI and a retained half-billion parameter text model. Both required the first generated token for a fixed addition prompt to decode to the expected digit. The runtime was a separate local Rust program using Candle 0.11.1 on CPU. The runtime license inventory remains incomplete. The evidence logs and model files stay private.

- **Full disk and process loss.** In a private Ubuntu mount namespace, fill a 1400 MiB ext4 image during replica preparation. The write failed with ENOSPC. Terminate the retry during a weight copy. Both interruptions left zero replica rows and a consistent catalog. After space was restored, the next retry verified the replica. A one-byte tokenizer change produced one damaged bundle and zero recovered custody records. With the saved tokenizer restored, rebuild recovered one copy and zero grants. The task passed twice with fresh homes, empty caches and no network route. Process traces showed no IP connection attempts. Both version 2 evidence logs matched. A changed or missing log made the observation stale.
- **Virtual disk disconnect and fresh guest.** Disconnect a SATA-backed virtual SCSI disk during a replica write. The writer returned an I/O error and the catalog reported zero backups. The test harness shut down on the error. After reattachment and reboot, ext4 replayed its journal. A retry verified all 995,141,620 bytes of the five-file local baseline. Transfer only the backup disk with the separately retained runtime, CLI and recipe to a second Ubuntu guest with two virtual CPUs, 4 GiB RAM and no network adapter. From the read-only disk, rebuild recovered one copy without transferring approvals. Verify the files, copy the task inputs, unmount the disk and check the recipe with full hashing. The separate inference program produced the expected digit with empty caches. No outbound route existed. Network attempts were not traced on this guest.

The guests shared a hypervisor. Physical unplug, loss of that host, other tasks and runtime portability remain unqualified. Calling an inference server on a different machine is a separate connectivity check and cannot serve as this offline task.

### Local explanation over SSH

A v0.18.0 Linux x64 candidate used a disposable empty vault with one disconnected volume. Preview attempted no requests. With no listener, explicit sending failed after one attempt and retained the local report. A temporary SSH reverse forward on IPv4 loopback then connected the guest to a laptop running Ollama with a local 27B model.

The command completed the tag lookup and one chat in 119 seconds. The model identified the unavailable disk. A separate offline `brief` completed during inference. The chat body matched the preview, the catalog and configuration checksums stayed unchanged and the report granted no transfer. This measures one setup. A cold model can take minutes, and a generated explanation can misinterpret even an accurate snapshot. In an earlier manual API probe, the model confused GB and GiB. The CLI keeps capacities out of the prompt and renders them locally.

## VM qualification runbook (Waves 77 and 78)

Use this checklist on a disposable Ubuntu 24.04 or 26.04 VM with the published `v0.25.0` archives to collect the remaining release-gate evidence for [#29](https://github.com/blisspixel/ModelPrepper/issues/29), [#80](https://github.com/blisspixel/ModelPrepper/issues/80), [#107](https://github.com/blisspixel/ModelPrepper/issues/107), [#112](https://github.com/blisspixel/ModelPrepper/issues/112), [#136](https://github.com/blisspixel/ModelPrepper/issues/136), [#137](https://github.com/blisspixel/ModelPrepper/issues/137), [#150](https://github.com/blisspixel/ModelPrepper/issues/150), and [#224](https://github.com/blisspixel/ModelPrepper/issues/224).

### 1. Clean install, provenance, and proxy fail-closed (#112, #136, #137)

1. Verify `SHA256SUMS`, `SHA512SUMS`, and GitHub build provenance before extracting:

   ```sh
   gh attestation verify modelprepper-v0.25.0-x86_64-unknown-linux-gnu.tar.gz \
     -R blisspixel/ModelPrepper \
     --source-ref refs/tags/v0.25.0 \
     --signer-workflow blisspixel/ModelPrepper/.github/workflows/release.yml
   ```

2. Run `modelprepper setup --budget 40GB --reserve 5GB --yes` on a clean account and time the walkthrough to a reviewed `add <repo> --review` (target under 10 minutes, zero unapproved payload transfers).

3. Configure an unreachable `socks5h://127.0.0.1:9` proxy and confirm `add <repo> --review` fails closed with no direct fallback and no credential or path leakage.

### 2. Headless timer and missing or replaced data disk (#80)

1. Configure `/srv/model-data` by UUID using [headless Linux setup](headless-linux.md) and confirm one successful scheduled `watch` pass.
2. Reboot the VM with the data disk detached, then again with a disposable wrong-UUID disk mounted at `/srv/model-data`.
3. Confirm zero `watch` starts, zero fallback writes on the OS disk, and that `modelprepper schedule system-health --data-uuid "$EXPECTED_UUID" --json` reports `missing` or `wrong_uuid` while keeping `last_trigger`, `last_attempt_utc`, and `last_success_utc` distinct.
4. Reattach the real disk and confirm recovery on the next tick.

### 3. Peak workspace and cold-storage scrub drill (#107, #238)

1. Record `df -B1` before staging, at peak staging, before publication rename, and after cleanup for both single-file and sharded transfers on shared and separate mounts. Keep `workspace_bytes` null until cross-OS bounds are verified.
2. Run `modelprepper scrub --max-bytes 1GB --oldest-first --json`, verify bit-rot detection on a disposable copy without deleting the damaged file, and heal with `modelprepper repair --plan "$PLAN" --from-replica "$BACKUP"`.

### 4. Linux desktop accessibility and narrow layout (#150, #224)

1. Launch `modelprepper-desktop` from the `v0.25.0` portable archive on Ubuntu 24.04/26.04.
2. Verify keyboard-only navigation (`Tab`, `Ctrl+1` through `Ctrl+5`, `Ctrl+R`, popup-safe `Escape`, scroll-to-focus), 200% scale, 360 px narrow window wrapping, Arabic bidi notice rendering, and Orca screen-reader labels. Record macOS Apple silicon and Windows x64 separately before cutting `v1.0.0`.

### 5. Offline GGUF runtime task and independent media (#29)

1. Restore a sealed small GGUF bundle (or RFC 8493 bag from `modelprepper export-bagit`) and a pinned CPU `llama.cpp` build from separate physical media onto a guest with no network adapter and empty caches.
2. Run `modelprepper readiness --recipe "$RECIPE" --path "$RESTORED" --full-hash --json`, `modelprepper inspect-gguf --bundle "$RESTORED"`, and one asserted prompt. Remove a runtime-only file to confirm failure diagnosis, restore it, and record hashes and elapsed time here.

## December 25, 2026 v0.25.0 VM and independent-media qualification drills

All drills below used the published `v0.25.0` Linux `x86_64` prerelease archives built from `9992f5b77cdae7be0656bad3a954ece891929394` (`main` CI run `51714839648`, Release run `51719219927`). Temporary drill vaults and directories were removed after verification.

### 1. Release provenance, clean-account onboarding, and proxy fail-closed (#112, #136, #137)

- Verified `SHA256SUMS`, `SHA512SUMS`, and GitHub SLSA provenance v1 attestations via `gh attestation verify` (`--source-ref refs/tags/v0.25.0`, signer workflow `.github/workflows/release.yml`):
  - `modelprepper-v0.25.0-x86_64-unknown-linux-gnu.tar.gz`: `90e5c2444e012016c9e5af6cc4ce812b6a21362f2966cb7880a6b8347257f208`
  - `modelprepper-v0.25.0-desktop-x86_64-unknown-linux-gnu.tar.gz`: `884a2c7f88dd9c0735e6e7ec80e67010b870c387b3822fe5de4a2347ebd84cea`
- On an Ubuntu 26.04 `x86_64` VM with isolated `HOME` and `XDG_CONFIG_HOME`, `setup --budget 40GB --reserve 5GB --yes`, `add --packs`, and `add Qwen/Qwen2.5-0.5B-Instruct --review` completed in 4 seconds (`transfer_authorized: false`, `decision: "pending"`, 999,602,607 selected payload bytes, zero weights fetched).
- Adding an unreachable `socks5h` proxy caused `add Qwen/Qwen2.5-0.5B-Instruct --review` to fail closed with `source_unavailable` (`retry: "transient"`), no direct fallback, and no proxy endpoint or path disclosure.

### 2. Bit-rot scrub, Reed-Solomon parity repair, Ed25519 signing, and encrypted backup/restore (#107, #238, #241, #244)

- On a disposable ext4 HDD vault on the Ubuntu 26.04 VM:
  - Imported a 262,162-byte two-file baseline, created 20% Cauchy Reed-Solomon parity (`10+2` shards, `103` stripes, `85,826`-byte sidecar), generated an Ed25519 owner key, signed the bundle manifest, and verified the signature against the public key (`verified`).
  - Flipped one byte in the payload file (`weights.bin`). `scrub --oldest-first` reported `ok: false`, `damaged_copies: 1`, and left the damaged file untouched on disk.
  - `parity repair` restored `weights.bin` (`repaired_shards: 1`, `verified_bytes: 262162`). Subsequent `scrub`, `verify-sealed` (`matched: true`), and `sign verify` (`ok: true`) all passed.
  - Saved an `MPENC001` encrypted catalog snapshot (`--encrypt --passphrase-file`), removed the test catalog, confirmed a wrong passphrase failed with `decryption_failed`, and restored the catalog with the correct passphrase and `--sha256` (`vault_id` and `custody_count: 1` matched).
- On a populated persistent Ubuntu 26.04 test vault upgraded from `0.21.0` to `0.25.0` (`state: "ready"`, `damaged_copies: 0`):
  - Sealed tool kits passed `parity create --redundancy-percent 10`, `parity verify`, `sign bundle`, and `sign verify`.
  - `scrub --oldest-first --max-bytes 20GB` returned `ok: true`, `checked_copies: 0`, `budget_reached: true` because the oldest unverified copy exceeded 20 GB, confirming budget enforcement.
  - Verified off-host backup copy of the catalog backup, config, and public key excluding the private signing key.

### 3. Offline GGUF runtime task, signed drill receipt, and cross-host BagIt recovery (#29, Wave 60)

- **Ubuntu 26.04 VM (`llama.cpp` `b13708` CPU build + `Qwen/Qwen2.5-0.5B-Instruct-GGUF` commit `9217f5db79a29953eb74d5343926648285ec7e67`):**
  - `restore-tools` recovered the sealed `llama.cpp` `b13708` kit, `view-export` wrote a read-only 2-file view (`491,411,375` logical / `491,413,504` allocated bytes), and `inspect-gguf` returned `status: "inspected"` with `0` findings.
  - Under `unshare --net` with loopback up, empty routing table, and empty `HOME` / `XDG_CACHE_HOME`, `llama-cli` answered `"What is the capital of France? One word."` with `"Paris."` in 4 seconds (`206.2 t/s` prompt, `47.4 t/s` generation; evidence log SHA-256 `da7858d9c6e1c4d6538ce8cd1a856a23764272bf4d6f9f0cc9893606fd4ce0e2`).
  - Signed a version-2 `selected-gguf-v1` recipe (`gguf-text-generation` capability, digest `1be4dc25ffb0a3d3cb1e482d003bca077d25b90a6f8b75e463dca59d8dd73daa`, model SHA-256 `74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db`, runtime SHA-256 `7e955bf824571eaffc91f4b419f12a88f6a8648a36b199b054043517faa5d670`) with `sign drill`. `readiness --full-hash --evidence-log` returned `offline_readiness: "task_passed"`, `drill_signature: "verified"`, `evidence_log.status: "matched"`, and `verified_bytes: 493015544`.
  - Temporarily moving `llama-cli` aside degraded `readiness` to `stale` with `1` diagnostic; restoring it returned `task_passed` and `drill_signature: "verified"`.
- **Second physical Linux `x86_64` host (NVMe SSD, VM catalog absent):**
  - Exported the sealed GGUF bundle via `export-bagit` (`3` payload files, `491,413,264` bytes) and transferred the bag, `llama.cpp` `b13708` archive, signed recipe, and evidence log.
  - `verify-bagit` returned `ok: true`, `oxum_matched: true`. `import-bagit` imported cleanly into a fresh vault as `local-baseline`. `readiness --full-hash --evidence-log` returned `task_passed`, `drill_signature: "verified"`, `evidence_log.status: "matched"`, `verified_bytes: 493015544`, `unverified_bytes: 0`, `network_contact: false`.
  - Under `unshare -rn` with loopback up, empty routing table, and empty `HOME` / `XDG_CACHE_HOME`, `llama-cli -ngl 0` answered `"Paris."` in 1 second (`461.6 t/s` prompt, `101.3 t/s` generation; evidence log SHA-256 `44331e9688babb1fbdf2a69a412a52e7308f52cc62ececeeb45c1dd1cc7c89e1`).
  - Note for operators: in a Linux network namespace, `llama.cpp` `b13708` hung after `Loading model...` when `lo` was left down; bringing `lo` up (`ip link set lo up`, still zero routes) and passing `-ngl 0` completed cleanly.

## December 26, 2026 v0.26.0 Linux qualification drills

All drills below used the published `v0.26.0` Linux `x86_64` prerelease archives built from `55bf02b8fee132931fb389abc980151515d88fab` (`main` CI run `51860264504`, Release run `51864009546`, 10 assets). Both archives passed SHA-256, SHA-512, and SLSA provenance v1 attestation verification (`--source-ref refs/tags/v0.26.0`). Temporary drill directories were deleted immediately after capture.

### 1. Release verification and host upgrades (#136, #151, #224)

- CLI archive SHA-256: `0dc6f32f58882eb3cc7fe2dbad18fa04949b6dfe95a12bb0583b201c3b7198c5`; installed binary SHA-256: `8d548673c9c32077ac12cc1e51d6a3a2bad59d4867a61719a8d1a2bf8ef3a454`.
- Desktop archive SHA-256: `8920c31e7a8aa79635f0360f25b1cbd2416a8a8765dc48b40e3c40a56c860216`; installed binary SHA-256: `5f2ce83d10e2cff210551536b6dea4d5155a65dc6ccac4b7c2cb8ef4e639e021`.
- Desktop `--check-version 0.26.0` and `--smoke-test` passed on Linux `x86_64`.
- `add --starter --json` measured `gpu_status: "measured"` (`gpu_vram_bytes: 2147483648`) and reported the archive-first `device_summary` on the desktop workstation.
- `mcp --print-config claude` emitted the read-only stdio configuration without editing external client files.
- On a populated headless Ubuntu 26.04 test vault (existing preserved originals intact, `0` damaged copies, pending reviews untouched):
  - `cluster --json` reported all existing preserved originals consistently with `network_contact: false`, `transfer_authorized: false`, `vault_mutated: false`.
  - `runner --target vllm` prepared `HF_HUB_OFFLINE=1 vllm serve` for the sealed `Qwen/Qwen2.5-0.5B-Instruct` safetensors copy (`offline_task: "untested"`, `vault_mutated: false`, `executed: false`).
  - `runner --target llama-cpp` and `runner --target lm-studio` prepared commands for the sealed `Qwen/Qwen2.5-0.5B-Instruct-GGUF` copy, including the explicit LM Studio move warning (`offline_task: "untested"`, `vault_mutated: false`, `executed: false`).
  - Pre- and post-upgrade catalog backups matched SHA-256 on both hosts with zero unintended vault mutation.

### 2. Retention persistence and CLI default fix (#140)

- On a disposable `10 GB` vault, `settings preset prepared` and `settings set stash-cap 4GB` wrote `[retention]` (`mode = "make-room"`, `keep_revisions = 2`, `stash_cap_bytes = "4 GB"`) with `policy_changed: false`.
- MCP `vault_retention_preview` with no arguments returned `mode: "make-room"`, `keep_revisions: 2`, `stash_cap_bytes: 4000000000`, `dry_run: true`, `removal_authorized: false`, `vault_mutated: false`.
- The live drill caught that `v0.26.0` CLI `retention-preview` still applied clap defaults (`keep-all` and `max_stored_bytes / 2`) when flags were omitted. Fixed on `main` so CLI `retention-preview` falls back to `RetentionPolicy::default_for(&located)`. Automatic deletion remains disabled pending explicit owner sign-off.

### 3. Read-only MCP parity, write refusal, and older-schema invariance (#151)

- On a disposable synthetic vault over stdio, `tools/list` exposed the 11 read-only tools (`vault_brief`, `vault_status`, `vault_alerts`, `vault_settings`, `vault_protected`, `vault_cluster`, `vault_tool_links`, `vault_retention_preview`, `starter_list`, `tool_guide`, `catalog_languages`).
- `vault_brief` and `vault_status` matched CLI `brief` and `status` (`vault_id` identical).
- Calling an unavailable write tool (`vault_decide`) returned JSON-RPC error `-32602` (`unknown or unavailable read-only tool: vault_decide`).
- On a copied disposable catalog downgraded to `PRAGMA user_version = 11`, running stdio MCP returned `isError: true`, `code: "catalog_upgrade_required"`, left `PRAGMA user_version` at `11`, and preserved the exact catalog SHA-256 (`f7a0aef70ce8a0a363cb832ec0f2c05f13ac52eadb0c2c6acffddc5b894b6da0`). The default vault remained untouched.

### 4. Recovery locator index, signed readiness pinning, workspace lifecycle, schedule health, and Omarchy schema (#134, #29, #107, #80, #19)

- `verify-locator --index` (offline, no `--plan`) returned `nominal_locator_count: 2`, `complete_match_count: 0`, `independent_origin_count: 0`, `false_redundancy: false`, `network_contact: false`, `vault_mutated: false`. Both unit tests (`recovery_index_detects_false_redundancy_and_validates_bounds` and `recovery_index_validates_bounds_origins_and_file_entry`) passed, covering shared-origin `false_redundancy: true` detection against a retained review.
- `readiness --full-hash --evidence-log --public-key` against a schema-2 `recorded_drill` signed with `sign drill` distinguished all three signature states: unsigned returned `drill_signature: "missing"`, matching key returned `drill_signature: "verified"`, and a second key returned `drill_signature: "key_mismatch"` (with `evidence_log.status: "matched"`). Note: `offline_readiness` stayed `"stale"` because the example recipe used a `named` runtime locator rather than a `retained` runtime artifact.
- `vault::seal::tests::workspace::workspace_lifecycle` passed on both same-filesystem and split-filesystem (`TMPDIR=/dev/shm`, `tmpfs`) runs.
- On the Ubuntu 26.04 VM, read-only `schedule system-health --data-uuid` returned `storage: "matched"`, `timer: "disabled"`, `journal_visible: false`, `last_outcome: "unknown"`, `transfer_authorized: false` for the real filesystem UUID, and `ok: false`, `storage: "wrong_uuid"`, `timer: "disabled"` for `00000000-0000-0000-0000-000000000000`.
- Read-only `omarchy plugin validate plugins/omarchy-presence` exited `0` (plugin not installed) and `node --test tests/omarchy-presence.test.mjs` passed `24/24`.

### Remaining open qualification boundaries

- Clean-machine install, rollback, keyboard/DPI/screen-reader accessibility, and narrow-layout checks on Windows `x64` and macOS Apple silicon remain open before `v1.0.0` (`#112`, `#150`, `#224`).
- Physical power-loss/unplug testing and live reboot-with-detached-disk qualification remain open (`#80`, `#107`).
- Live Omarchy shell session verification (`#19`) and optional interactive write paths for MCP/TUI (`#151`) remain separate tracks.
- Automatic retention removal (`#140`) stays gated on explicit owner sign-off and cross-OS recovery confidence; dependency holds `#148` and `#177` expire `2027-03-12`.

## December 26, 2026 v0.27.0 Linux qualification drills

All drills below used the published `v0.27.0` Linux `x86_64` prerelease archives built from `8ecb2b569b0a69ab0c19e439f7fe355ab5e89751` (`main` CI run `51944716803`, Release run `51950367824`, 10 assets). Both archives passed `SHA256SUMS`, `SHA512SUMS`, and SLSA provenance v1 attestation verification (`--source-ref refs/tags/v0.27.0`). Temporary drill directories were removed immediately after verification.

### 1. Release verification and host upgrades (#224, #112)

- CLI archive SHA-256: `7278e8ac35efbcca95e677228e57afbedb329338db5bfa7b49627282fd10180f`; installed binary SHA-256: `ffa7a5bcc724f6745c82d181574410f52841c1422f744305943c2e97de0a1c2e`.
- Desktop archive SHA-256: `4231c3ef4a8025eb42065f747b0b0ae0739b2041a86b8d5177ff5ecb006b6ed7`; installed binary SHA-256: `daea8bfb1abdbf105f20bd92daa29ca0c35c9cf5373de8c760c6cc08dde9fad2`.
- Desktop `--check-version 0.27.0` and `--smoke-test` passed on Linux `x86_64`.
- Live `modelprepper update --check --version v0.27.0 --json` reported `status: "up_to_date"`, `prerelease: true`, `updated: false`. Default `update --check --json` refused prereleases with `no_stable_release`. Setting `HTTPS_PROXY` and `ALL_PROXY` to an unreachable `socks5h://` loopback port failed closed with `release_unavailable` and did not echo the proxy endpoint.
- On a populated headless Ubuntu 26.04 test vault (existing originals intact, `0` damaged, pending reviews untouched), `runner --target ollama` emitted `MOD=$(mktemp)` with cleanup and no `/tmp/Modelfile`, and pre-/post-upgrade catalog backups matched SHA-256.

### 2. Post-quantum bundle signing, renewal chains, drill receipts, and trust anchors (#260)

- Generated `0600` owner keys for `ed25519`, `ml-dsa-65`, and `hybrid-ed25519-ml-dsa-65` on a disposable vault.
- An `ed25519` bundle signature was rejected under `--policy pq-required` and past `classical_deprecation_unix` (`signature_policy_rejected`).
- Non-destructive renewal (`ed25519 -> ml-dsa-65 -> hybrid-ed25519-ml-dsa-65`) verified with full 3904-hex ML-DSA-65 `--public-key` pinning (`historical_verified_count: 1`) and 64-hex hybrid `key_id` pinning (`historical_verified_count: 2`). An active trust anchor passed (`trust_anchor_matched: true`), and a revoked anchor failed with `signature_key_revoked`.
- `sign drill` with `ml-dsa-65` passed `readiness --signature-policy pq-required --public-key <3904-hex> --trust-anchor` (`offline_readiness: "task_passed"`, `drill_signature: "verified"`, `drill_post_quantum_verified: true`). Renewing with `hybrid-ed25519-ml-dsa-65` passed `hybrid-required` (`drill_historical_signatures: 1`) and degraded to `stale` (`key_revoked`) against a revoked anchor.

### 3. MCP `vault_runner_handoff` and retention parity (#151, #140)

- Over stdio, `tools/list` exposed 12 read-only tools; `vault_runner_handoff` returned `mktemp`-based Ollama and `llama-server` commands; write tool `decide` was refused (`-32602`); and catalog SQLite SHA-256 stayed byte-identical before and after (`6b9150d867c829be2426e3014bb52380dcb7fd6a02bcbe27fe938a2f685821af`).
- `settings --config <cfg> preset prepared` followed by `retention-preview --config <cfg>` returned `dry_run: true`, `mode: "make-room"`, `keep_revisions: 2`.
- `verify-locator --index` without `--plan` returned `nominal_locator_count: 2`, `independent_origin_count: 0`, `false_redundancy: false`.

## December 26, 2026 v0.28.0 Linux qualification drills

All drills below used the published `v0.28.0` Linux `x86_64` prerelease archives built from `4b43e853e1c5794c14d173f02c79b3f69a9ddf79` (`main` CI run `51983233119`, Release run `51988845370`, 10 assets). Both archives passed `SHA256SUMS`, `SHA512SUMS`, and SLSA provenance v1 attestation verification (`--source-ref refs/tags/v0.28.0`, signer workflow `.github/workflows/release.yml`). Temporary drill directories were removed immediately after verification.

### 1. Release verification, offline dual-checksum installer, and host upgrades (#112, #224)

- CLI archive SHA-256: `0dae0b098196cd4c407e22225ada0b00e39d989b6734d039e025f96e2f83457f`; installed binary SHA-256: `cebb9e9789736e2f682c76d1dfdbd987594dccdedc17d95bee185ea5321f08a5`.
- Desktop archive SHA-256: `4ab97b23b699203c113235afd8ad570a6329ee9b4ad353a105ca0575c596cb99`; installed binary SHA-256: `f9de7b9fd959a06084f6cdbadb267a676bbc7e5ead13bc918f2057462d3d84ce`.
- Desktop `--check-version 0.28.0` and `--smoke-test` passed on Linux `x86_64`.
- Offline `sh install.sh --version v0.28.0 --archive <cli-archive> --sha256 <sha256> --sha512 <sha512> --install-dir <tmp>` installed `modelprepper 0.28.0` matching the verified binary SHA-256. Re-running with one hex character altered in `--sha512` exited non-zero (`archive SHA-512 checksum mismatch; existing installation was retained`) and left the existing binary SHA-256 unchanged.
- Upgraded both an empty-custody Linux workstation and a populated headless Ubuntu 26.04 test vault with pre-upgrade `0600` catalog backups, preserving all existing originals, `0` damaged copies, and all pending reviews untouched.

### 2. Starter rush-order evidence and TUI retention config parity (#136, #140)

- On the empty-custody workstation, `add --starter --json` returned `rush_stage` (`first_minutes` for `tiny-cpu` and `small-text`, `first_hours` for `general-text`), `custody_status: "not_in_vault"`, and `offline_task: "untested"`.
- On the populated headless Ubuntu 26.04 test vault, `add --starter --json` reported `custody_status: "recorded_in_vault"` for the preserved starter entry while keeping `offline_task: "untested"`.
- `tui --tab retention --once` honored the config's default `keep-all` retention policy (`dry_run: true`, `removal_authorized: false`) rather than forcing `make-room`.
