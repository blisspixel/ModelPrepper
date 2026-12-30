# Getting started with the prototype

Read [current status](implementation-status.md) before setup. This version initializes and inspects a vault. `fetch` can seal one granted revision, and `replica`, `rebuild`, and `import` can copy or record local bytes. `watch` can fetch a new commit only when that plan already has a grant. These examples do not download weights and do not run a watch.

Start with one disk. A verified original can stand on its own. A catalog backup protects records and approvals separately from model files. After setup, choose a [single model or publisher preferences](keep.md) in a source build, or follow the individually reviewed workflow below. If a publisher stops serving a watched model, [check what fits on spare storage](replica-budget.md) before deciding whether to make an extra copy.

## Build and run

Install Rust and let rust-toolchain.toml select the tested toolchain. Run cargo build --locked --release from the project directory.

The binary is target/release/modelprepper on Linux/macOS and target/release/modelprepper.exe on Windows. Invoke it directly or use cargo run --locked --release -- followed by a command.

## Preview an empty vault

When you launch `modelprepper` with no arguments in an interactive terminal and the default config is absent, the same preview opens automatically. Run `modelprepper setup` to inspect local storage without contacting a publisher or writing files. The default folder is ModelPrepper under your home directory. For a different disk, confirm that it is mounted, then choose a new or empty folder directly under an existing directory. The folder will contain the catalog, the models and a sibling staging folder. For separate catalog and data disks use [manual configuration](#configure-and-adopt-storage).

```text
modelprepper setup --root my-vault --budget 400GB
modelprepper setup --root my-vault --budget 400GB --yes
modelprepper status
```

With the default locations and reserve, the preview prints a complete confirmation command when it fits the terminal. If you chose custom paths or a reserve, repeat the original command with the displayed budget and confirmation flags. Keep your original folder and config arguments.

The preview suggests half of free space after the reserve, rounded down to whole GB or MB and capped at 500 GB. Choose a smaller budget on a smaller disk. When omitted, the reserve is 10% of the space available at setup, capped at 20 GB. Pass `--reserve` to choose a fixed amount. See [storage layouts](storage-layouts.md). The storage limit applies to preserved payload. Temporary downloads and publication require extra space. No space is preallocated.

Keep the same `--root`, `--reserve` and `--config` options you used for the preview. Set the budget once and append `--yes` to create the vault. The program checks the disk again. `--yes` creates an empty vault and config only. It never authorizes a model, schedules a task or tests a runtime. Use `settings` to inspect the weekly transfer cap before approving anything. If config creation succeeded but initialization stopped, check the disk and run `init` with the saved config.

## Choose a lineup for your hardware

`add --starter` offers three introductory text models. For an initialized vault, `lineup` compares a wider dated list with the remaining quota, available disk, reserve, weekly allowance and saved reviews. It works offline.

For multiple vaults, pass an absolute `--config FILE` to `add --starter` or `add --packs`. The [review suggestions](contracts.md) then include the selected path. Keep those reports private.

```text
modelprepper lineup --budget 20GB --memory 24GB
modelprepper lineup --memory 128GB --include-community
modelprepper lineup --memory 160GB --budget 1TB --json
modelprepper lineup --memory 24GB --archive --budget 2TB
```

Add `--config FILE` for a nondefault vault. On a 500 GB laptop, start with an additional budget you can spare. On a storage server, set the memory of the machine that will run one model. These are decimal sizes. Omit `--memory` to use detected system RAM. Unknown memory cannot establish a fit. `--archive` includes candidates beyond the target. `--include-community` opts into abliterated variants whose behavior and quality require independent evaluation.

Read the rows marked `+` as candidates for review. Replace `CONFIG` in the suggested command with your config path. If a review already exists, inspect its exact plan ID in JSON with `proposals show --plan ID`. Review the evidence before using `decide` and `fetch`. The command never grants approval. A blocked choice leaves a gap to investigate.

Even in archive mode, `above_transfer_file_limit` excludes a known file over 50 GB. A model can exceed 50 GB in total if each shard fits. A saved review supplies exact file sizes. Before review, the shortlist can only flag known exceptions such as the 101.54 GB shard in the pinned DeepSeek V4.1 Flash selection.

| Target | Examples from the December 2026 snapshot | What to test |
| --- | --- | --- |
| Small CPU host | Qwen2.5 0.5B Instruct Q4, about 0.49 GB | A short response in a fresh offline runtime |
| 24 GB | Qwen3 14B Q4, 9 GB, or 30B A3B Q4, 18.6 GB | Try the smaller one first. Measure context cache, system and runtime overhead. |
| 128 GB | Qwen4 35B A3B Q4, 35.2 GB, or gpt-oss-120b, about 65.3 GB for the selected files | Check quantization support and the exact template. The vision projector is separate. |
| 160 GB | Qwen4 original, about 113.7 GB, or Qwen3 235B Q4, 142.2 GB | The larger split set leaves limited room for context and other applications. Check every shard. |

These targets are planning estimates. RAM, dedicated GPU memory and unified memory are different constraints. Active parameter counts alone cannot size a model. A storage server may keep many models for other machines. Confirm each real task with an [offline drill](validation-drills.md#offline-task-and-restore).

The pinned list in [lineup.json](../resources/lineup.json) covers chat, coding, translation, retrieval, vision, speech and reasoning. Publisher metadata can change and a model card can lack the license file or companions required by the vault. For newer leads, use `discover-hub` and compare exact files before review. No popularity signal can authorize transfer.

The 2026-12-29 source lineup has 26 pinned candidates. For smaller reasoning tasks, compare Qwen3 0.6B Q8 (0.65 GB), Qwen3 4B Q4 (2.5 GB), DeepSeek R1 Distill Qwen 1.5B (3.6 GB) and gpt-oss-20b (13.8 GB). These are approximate download sizes. Check the runtime supports the exact format and prompt template. The review date describes the list, not the release dates or proof of a successful run.

For multilingual search, the [Granite 97M R2 card](https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2) includes a cross-language retrieval example. Source review selected about 220 MB including weights, tokenizer and documentation. The profile excludes the Sentence Transformers module and pooling files. Save the exact pooling recipe and test it in your runtime before depending on a search index.

In a 2026-12-29 review, all four smaller reasoning options passed source checks. Qwen3 Embedding 0.6B, Whisper Small and Qwen3 VL 2B each returned `license_needs_review` and `missing_required_role`. Keep those entries as research leads. Check the exact revision and required companions before planning an offline task. A review neither downloads weights nor proves the model runs.

## Configure and adopt storage

```text
cargo run --locked --release -- config init --output config.local.toml --catalog catalog --volume models
cargo run --locked --release -- config check --config config.local.toml
cargo run --locked --release -- init --config config.local.toml
cargo run --locked --release -- status --config config.local.toml
```

Without `--output`, `config init` writes the standard location (`$XDG_CONFIG_HOME/modelprepper/config.toml`, else `~/.config/modelprepper/config.toml`, on Linux, `~/Library/Application Support/ModelPrepper` on macOS, `%APPDATA%\ModelPrepper` on Windows, or `MODELPREPPER_CONFIG`), and later commands find it without `--config`. The generator refuses to overwrite its output. Catalog and volume paths resolve relative to the config file, even from another working directory. Absolute paths are supported.

On macOS, some system paths such as /var and /tmp are symlink aliases. Relative paths resolve against the canonical config location. For explicit absolute paths, use the real filesystem location; ownership checks reject symlink ancestors.

Use a local catalog filesystem and separate storage directories. ext4, APFS, and NTFS are the baseline. btrfs, xfs, tmpfs, and zfs also work locally. A network share cannot hold the catalog. FAT and exFAT are refused. First initialization adopts empty directories. `import` records an existing local folder as a baseline. The identity marker connects each storage directory to this vault. `status` names the filesystem of a mounted volume.

Storage/transfer limits are configuration, not preallocated space. Init stays offline even with configured watches. Status reports free bytes for a matching mounted volume. `budget` and `kit` compare pinned sizes and do not reserve space or account for jobs.

## Choose a network route

Use `modelprepper status` to see the route the current process would use. It does not connect to a server. A scheduled job may have different environment variables from your terminal. Put the route in the vault configuration when both should use the same proxy.

In a terminal you will see a line such as `Connecting to huggingface.co (direct)` before the first request to each host. A redirect can add a different host. These notices omit the model name, URL path and proxy address. They stay out of JSON and unattended logs. Other output can still include local paths and model names. See [privacy on disk](storage.md#privacy-on-disk).

For a SOCKS proxy already listening locally on port 9050, add this table at the end of the TOML file.

```toml
[network]
proxy = "socks5h://127.0.0.1:9050"
```

The `h` delegates destination name lookup to the proxy. ModelPrepper neither starts Tor nor confirms what service runs behind the proxy. A proxy can observe destination hosts. Use a proxy you trust and keep credentials out of the file.

With a custom config path, pass it to `resolve`, `verify-local --repo` and `update` too, or set `MODELPREPPER_CONFIG`. Otherwise these commands use the standard config if present. A proxy failure stops the request. If the route is blocked, check the configured URL and [environment variables](contracts.md#network-routing) before retrying. To check files without a request, use `verify-local --config config.local.toml --plan <id> --path <dir>`.

## See and change settings

```text
modelprepper settings
modelprepper settings set quota 400GB
modelprepper settings set weekly-cap unlimited
modelprepper settings set keep-free 50GB
modelprepper settings set downloads-folder /data/modelprepper-stage
```

`settings` lists the models folder, quota and how much of it is used, the free-space reserve, the downloads folder, the weekly cap, approval, kept file types, licenses, watched models, the check schedule, and retention, each with a one-line explanation and the command that changes it. `settings set` accepts sizes like `400GB`, `1.5TB`, or `20 GB`, keeps your comments in the file, and checks the whole file before saving it. Changing the quota, reserve, or weekly cap changes the vault policy: reviews saved before the change need approval again before they download, while copies already saved stay saved and are still recognized by `watch`. The manual configuration starts with a 500 GB quota, 20 GB kept free, 5 TB per week, downloads in `modelprepper-stage` beside the models folder, and every saved revision kept.

## Inspect a source

```text
cargo run --locked --release -- resolve --repo Qwen/Qwen2.5-0.5B-Instruct --revision main
```

Only public, ungated official Hugging Face model repositories are supported. A branch is resolved to an exact commit before evidence is read. Output includes the pinned inventory, file roles, license evidence, layout assessment, and transfer_authorized=false.

Matched evidence meets the narrow current text matcher. Missing/conflicting evidence needs review. Configuration checks do not establish runtime compatibility. This example demonstrates inspection, not a workload or hardware recommendation.

A terminal shows a short text verdict. Redirects, pipes, and `--json` stay on one compact JSON object unless you pass `--pretty`. A repository Hugging Face answers with HTTP 401 is `repository_not_found_or_private`. A missing branch, tag, or commit is `revision_not_found`.

## Download a model

Save a review, approve it, then fetch it. Approval is your decision for that exact commit and file set; nothing downloads without it.

```text
cargo run --locked --release -- propose --config config.local.toml --repo Qwen/Qwen3.8-27B --revision main --json
cargo run --locked --release -- decide --config config.local.toml --plan <plan_id> --decision approve
cargo run --locked --release -- fetch --config config.local.toml --plan <plan_id>
```

Partial downloads wait in the downloads folder (see `settings`; `--stage` overrides it), which must be outside the catalog and every volume. `fetch` downloads in bounded segments, verifies every file against the publisher's hashes, and publishes the folder only when all of them match. An interrupted fetch resumes from the stage. The weekly transfer cap, the storage ceiling, and the free-space reserve still apply. A configured `watch` downloads a new commit only after you approve it. To cancel, reject the review: `decide --decision reject` drops the grant and keeps anything already sealed.

### Keep a practical GGUF copy beside the originals

The vault default stays `publisher-safetensors-v1`, the publisher's original weights. To also keep one quantization small enough for your machine, name it for that one review or watch. Use `resolve` to find the exact file name first.

```text
cargo run --locked --release -- propose --config config.local.toml --repo <org/model-GGUF> --profile selected-gguf-v1 --select model-Q4_K_M.gguf --json
```

A watch can keep the same choice on every check:

```toml
[[watches]]
source = "huggingface"
repo_type = "model"
repo_id = "<org/model-GGUF>"
revision = "main"
update_policy = "propose"
profile = "selected-gguf-v1"
select = ["model-Q4_K_M.gguf"]
```

The review keeps only the named files plus the repository's license and notice files, and records the profile and selection it used. It shares the vault's catalog, quota, weekly cap and reserve with the originals, and seals into its own folder, so two quants of one commit can sit side by side. Approve and fetch it like any other review. A quantization cannot restore the original weights' precision, so keep the original too. [Inspect the saved GGUF](#inspect-a-saved-gguf) separately before considering an offline task. Changing a watch's `select` list saves a new review that needs its own approval.

## Keep tools offline

See [six months with unreliable internet](offline-tools.md) for a local agent, coding environment or model editing setup. Run `modelprepper tool-guide` to read the checklists with no network or vault.

A model can outlast the software needed to use it. Start with a task you depend on, such as transcribing a recording on a laptop, and save the pieces needed to repeat it.

1. Collect the exact runtime archive or installer for your operating system and processor, required libraries, offline installation instructions and a small example with an expected result. Keep license terms, original source URLs, release identifiers, trusted checksums and verification material. Test that the installer works without a download. Preserve archives intact because copying unpacked files does not preserve executable bits or symlinks.
2. Put only the files you intend to keep in a dedicated folder outside the vault, catalog and staging area. Remove secrets. The tool copies every listed file, including scripts, as inert bytes. It does not download, unpack or run them.
3. Run the following preview. Check its source, destination, size and complete file list. Repeat with the printed `--confirm` digest to save the exact set on the default disk.

```sh
modelprepper keep-tools --path "/path/to/prepared-folder" --name text-runtime-linux
```

4. Keep the returned plan ID with your model notes. Use `verify-sealed --plan PLAN_ID` for file integrity. The local label is independent of any publisher claim. Confirm the publisher separately before installing anything.
5. Choose an existing absolute parent outside the vault, staging and catalog. Preview the restore, then repeat with the new confirmation digest. Replace all three placeholders with your values.

```sh
modelprepper restore-tools --plan PLAN_ID --parent "/absolute/restore-area"
modelprepper restore-tools --plan PLAN_ID --parent "/absolute/restore-area" --confirm RESTORE_DIGEST
```

Link a preserved model plan to an exact kept tool set, then inspect or verify both copies on disk without executing anything:

```sh
modelprepper link-tools --plan MODEL_PLAN_ID --tools TOOL_PLAN_ID --note "CPU runtime"
modelprepper tool-links --plan MODEL_PLAN_ID --verify
```

6. Only use a folder after a successful restore. If interrupted, leave the incomplete folder alone and preview with a different parent. Check the publisher before installing. Start a clean environment with networking off. [Run the example](validation-drills.md#offline-task-and-restore) and record the outcome, runtime version and model revision. Repeat after changing either.

Keep a second location for anything irreplaceable if you can. A disconnected drive elsewhere can protect against a lost machine. Two folders on one disk share the same failure risk. Keep a separate private catalog snapshot and configuration. A mirror is a possible source, and it can disappear too. Check rights before sharing anything. ModelPrepper does not seed or publish files.

## Inspect a saved GGUF

Point the CLI at the folder containing `modelprepper-bundle.json` on either disk. Use a stable local folder and stop other writers first. The command does not need a catalog, network or running model.

```sh
modelprepper inspect-gguf --bundle "/path/to/saved/folder"
```

A result of `inspected` means the supported structures fit their declared layout. Read each file's template result. To compare the default chat template against one you independently reviewed, add `--template-sha256` followed by the 64 lowercase hex characters of its SHA-256. Use the exact bytes, including whitespace. Do not take the reference from the file under inspection.

- **Review needed** can mean unexplained bytes, an incomplete check or a different template. Keep the original unchanged. Check the source and review the difference before using it.
- **Unsupported** means the reader does not cover this format or size. **Not inspected** means no selected file could be checked. Check the manifest and reconnect missing disks.
- Compare the reported bundle ID with the plan you intended to check. Run `verify-sealed` separately to check file integrity. A successful inspection cannot establish safety, license rights or offline usability.

For limits and structured output see [the inspection contract](contracts.md#gguf-structure-inspection).

## Verify a copy you already have

Use the exact commit from inspection and the full `plan_id` returned by `propose`. The two subsequent commands use that saved review offline.

```text
cargo run --locked --release -- propose --config config.local.toml --repo Qwen/Qwen2.5-0.5B-Instruct --revision <commit> --json
cargo run --locked --release -- verify-local --config config.local.toml --plan <plan_id> --path ~/Downloads/qwen
cargo run --locked --release -- adopt --config config.local.toml --plan <plan_id> --path ~/Downloads/qwen --copy
```

`verify-local` only reads the local folder. `--repo` still resolves the commit from the publisher. With `--plan` and `--config` it uses the saved review and does not use the network. Exit status is non-zero when a required file is missing or does not match, or when an optional file is present but damaged. The message names that file. An optional file that is absent is reported as excluded and is left out of the copy. A file the plan does not select, such as a pickle weight or repository code, is never opened and is also reported as excluded. `adopt` requires a pending or approved (not rejected) review whose license evidence matched, copies or moves only that frozen matched set through a staging journal, re-checks the destination, and records `upstream-verified (local source)`. A successful adopt can print a preservation receipt. A mismatch does not. That is not a local-baseline import. `import` records bytes without this upstream proof and keeps the provenance `local-baseline`. Interrupted adoption resumes; a failed hash removes the staging copy and does not publish a partial tree.

`local list` reads Ollama manifests from `OLLAMA_MODELS`, `~/.ollama/models`, and `/usr/share/ollama/.ollama/models`. It does not contact Ollama and does not change the store. Without `--config` every tag is `not_checked`. With `--config` the command compares manifest digests with digests already recorded in the catalog and names missing roles when the match is partial. A recorded match survives an unplugged disk because it is catalog history, not a live hash of the volume. A missing store is explained in the output instead of failing with only an error code.

## Preview local metadata

```text
cargo run --locked --release -- plan --config examples/config.toml --inventory tests/fixtures/inventory.json --available-bytes 500000000000
```

This inventory is synthetic. Every local preview contains local_inventory_untrusted and transfer_authorized=false. Available bytes are a supplied observation, not a reservation. A GGUF derivative preview requires profile `selected-gguf-v1` and one `--select` path per file. `budget` and `kit` compare pinned sizes with the storage ceiling. Neither command contacts a publisher, reserves bytes, or authorizes a transfer. See [contracts](contracts.md).

```text
cargo run --locked --release -- budget --config examples/config.toml --request examples/budget.json
cargo run --locked --release -- kit --config examples/config.toml --kit examples/kit.toml
```

## Check a copy against a disk allowance

Use a full plan ID from `modelprepper status --json`. For example, if you can spare 20 GB for the payload on a second disk, run the following from a source build.

```text
cargo run --locked --release -- verify-sealed --plan <plan_id> --target-free 20GB
```

This reads every selected file on the current disk. A match can still be too large for the destination. The comparison excludes temporary space, filesystem overhead, runtime files and memory. It does not reserve space or make a replica. A GGUF copy can match while its readiness profile is unsupported. A successful task on another quant or the original weights does not test that copy.

## Check offline readiness

```text
cargo run --locked --release -- readiness --recipe examples/recipe.json --path examples/readiness
```

The recipe is local JSON. The directory is the retained files. A missing directory is reported and is not created. The report keeps integrity, capability closure, rights, and readiness separate. Matching small files still leave readiness `untested` until a real network-disabled drill is recorded. A package name or URL is not a retained runtime. Ordinary preflight leaves a retained runtime larger than 2 MiB `unverified`. Use `--full-hash` to hash it. A present runtime that does not match its declared bytes is `damaged`. Neither is called missing. See [preservation](preservation.md).

If something is missing, start with the first file listed. Check that the intended disk is mounted before replacing anything. For a runtime stored separately, pass `--runtime-root` with the folder containing the package. The terminal shows up to five file problems. Use `--json` for the full `diagnostics` list and check relative filenames for private information before sharing.

## Add a disk to an existing vault

Save the configuration and a [catalog backup](installation.md#before-upgrading). Pause scheduled jobs. Mount the intended disk and create an empty folder on it. Replace the path below with its absolute path.

```text
modelprepper add-volume --config config.local.toml --label backup --path /mnt/second/models
```

Check the vault and destination. Two folders on one filesystem can fail together. Repeat the command with `--confirm` and the full digest printed by the preview. If anything changed, preview again. Check `modelprepper status --config config.local.toml` and save the updated configuration alongside a fresh catalog backup. Registration copies no files from your models.

## Replicas, verification, catalog backup, and offline rebuild

Once a model is in custody (via `adopt`, `fetch`, or `import`), you can copy it to a second configured volume, verify either copy offline, snapshot the private catalog, and rebuild from on-volume bundles if the catalog is lost:

```text
cargo run --locked --release -- replica --config config.local.toml --plan <plan_id> --volume backup
cargo run --locked --release -- verify-sealed --config config.local.toml --plan <plan_id> --volume backup
cargo run --locked --release -- catalog-backup --config config.local.toml --output catalog-snapshot.sqlite3
cargo run --locked --release -- rebuild --config config.local.toml
```

Use `import --config config.local.toml --path <dir> --repo <org/model> --revision <40-hex> --volume primary` for a local folder that has no upstream proof (`local-baseline`). Installed release binaries can check or apply updates on demand with `modelprepper update --check` and `modelprepper update` (see [installation](installation.md)).

## Shared collections and catalog discovery

Operator-written collection lists (see [examples/collection.toml](../examples/collection.toml)) stay completely offline and never download, rank, resolve, or retire copies:

```text
cargo run --locked --release -- collection preview --file examples/collection.toml
cargo run --locked --release -- collection store --config config.local.toml --file examples/collection.toml
cargo run --locked --release -- collection list --config config.local.toml
cargo run --locked --release -- collection show --config config.local.toml --name <name>
cargo run --locked --release -- collection custody --config config.local.toml --name <name>
cargo run --locked --release -- collection select --config config.local.toml --name <name> --file examples/selection.toml
cargo run --locked --release -- collection diff --config config.local.toml --file examples/collection.toml
cargo run --locked --release -- collection export --config config.local.toml --name <name> --output exported.toml
cargo run --locked --release -- collection remove --config config.local.toml --name <name>
```

- Entries may record `representation` (`original-required`, `original-preferred`, or `selected-derivative`), kit-slot `categories`, per-slot `ceilings`, `base_repo`/`base_revision`, attributed evaluations, `evidence`, and `provenance`. None of those fields trigger downloads, ranking, or retirement.
- `collection custody` matches stored entries against custody rows by exact `repo_id` and `resolved_revision` text (labeling 40-hex commits `commit` and other strings `name`), sums `measured_bytes` only when matching manifests agree, charges a category ceiling only when every entry naming that category is measured, lists replica counts and declared dependents, and explains why retirement stays blocked.
- `collection remove` deletes only that stored list and leaves archived model revisions untouched.
- `discover --file examples/discovery.toml` searches only the embedded reviewed source catalog by explicit `role`, `status`, or `id` in catalog order (no hub search, no ranking, no network).
- `verify-sealed --config config.local.toml --plan <plan_id>` hashes one sealed custody plan (or add `--volume <label>` for a recorded replica) without following directory symlinks or reading other plans.

## Download hours

To start new download segments only between 22:00 and 06:00 UTC every day, run the following with your vault configuration.

```sh
modelprepper settings set download-window 22:00-06:00
modelprepper status
```

The start minute is included and the end minute excluded. Convert local hours to UTC and check again after daylight saving changes. Restore unrestricted hours with `modelprepper settings set download-window always`.

This applies to `fetch`, desktop downloads and `watch`. A running job keeps its starting configuration. A segment already in flight can finish. Retry during the next window with the same downloads folder. Source reviews and metadata checks can still contact publishers. Choose a [check frequency](#check-timer) that falls inside the window if using scheduled downloads. A window alone never starts a job or grants approval.

## Local briefing

Run `modelprepper brief` on the machine holding the catalog. Start with unavailable disks, then check saved access changes and pending reviews. The last observation dates an open event. An empty list cannot tell you whether the publisher is reachable today.

The briefing works without a model, provider or timer. It reads saved observations and measures disk space. Run `status` locally for disk names and quota usage, `alerts` for sources and `proposals list` for individual decisions. Check the exact plan before authorizing a transfer.

### Check access to one weight file

A hosted API can close while public weights remain available. Use `scout` to check the file itself. Copy the repository, full commit and file path from your review. Replace the example values below. The first command previews the exact URL offline.

```text
modelprepper scout --repo owner/model --revision COMMIT --file model.safetensors
modelprepper scout --repo owner/model --revision COMMIT --file model.safetensors --check --json > before.json
modelprepper scout --repo owner/model --revision COMMIT --file model.safetensors --check --previous before.json --json > after.json
modelprepper scout --repo owner/model --revision COMMIT --file model.safetensors --previous before.json --replay after.json
```

Only use `--check` when you want Hugging Face to receive the repository, commit and file path. Add `--config FILE` to use your configured route. The check stops before downloading weights. It cannot prove that the linked bytes are retrievable.

Keep a successful first observation. Check again later, writing to a **new** filename each time. Shell redirection can erase an earlier report before the command starts. Replay compares dated observations offline. Use reports you trust because local JSON can be edited.

For context, add `--feed FILE` for each local news feed. Run `news-check --feed FILE` to see individual stories. A headline alone cannot prompt a preservation review. If the publisher now reports gated access or a missing file or revision, check your copies and permissions. An ambiguous failure calls for a retry.

### Optional Ollama explanation

Use a trusted, local-only Ollama server with an installed GGUF model. Substitute its exact name and tag for `example:small`. The CLI never installs a model. On a small computer you can keep using `brief` without any inference cost.

```sh
modelprepper explain --ollama example:small --json
modelprepper explain --ollama example:small --send-local
```

The first command stays offline. Inspect `request` for the proposed chat body. The second reads a **fresh** snapshot, checks the local tag and asks for one explanation. It sends counts, catalog readiness and the default disk condition. Disk capacity, observation dates, paths, vault identifiers, saved model names and publisher content stay out of the prompt. The server sees the requested inference tag and can log the prompt. Keep the full report private.

Compare the generated text with the local facts. A model can misread a count or invent a conclusion. Never run commands from its response. If the server is unavailable, the command returns a failing status with the local report. Run `modelprepper brief` to continue offline.

#### Use a laptop from a small VM

Keep Ollama listening on the laptop's loopback address. On a **trusted single-user guest**, you can forward one loopback port over SSH. Run this on the laptop after verifying the guest's SSH host key. Replace the host, tag and configuration path.

```sh
ssh -o ExitOnForwardFailure=yes -R 127.0.0.1:21434:127.0.0.1:11434 user@vault-host
```

In that SSH session, run the preview first. Exit the session to close the tunnel.

```sh
modelprepper explain --config /path/to/config.toml --ollama example:small --port 21434
modelprepper explain --config /path/to/config.toml --ollama example:small --port 21434 --send-local
exit
```

The forward exposes the **whole Ollama API** to processes on the guest while connected. Avoid shared hosts and SSH servers that force a wildcard bind. Check the local listener before sending. Use a server with [cloud features disabled](https://docs.ollama.com/faq). Loopback cannot establish what a server does with the data. This command uses direct loopback only, independently of publisher proxies. See the [request limits](contracts.md#ollama-explanation).

## Publisher alerts

```sh
modelprepper alerts
modelprepper alerts --json --fail-on-open
```

Read unresolved access changes in the local catalog. The second command exits unsuccessfully on open alerts so a monitor can notify you. Check for a valid report and `open_count` to distinguish an alert from a command failure. A missing revision, inaccessible repository or restricted access says nothing about the publisher's motives. Network errors alone create no alerts. A later successful watch of that source and revision clears the alert. History stays in `status --json`.

An empty list is not a live availability check. Read `unknown_upstream_history` after recovery and check the last watch result separately. No email or external notification is sent.

## Check timer

Preview again after any configuration edit, including a change of watched repositories. Compare the planned starts against download hours. For example, daily at 00:05 UTC misses a 01:00-06:00 window. An hourly check can catch it. Interval timers on macOS have no fixed UTC start. Host delays, clock changes and sleep can affect actual runs. After a failed install, inspect the host scheduler even if the previous timer files were restored.

`schedule preview` shows the timer that would run one `watch` pass at the configured check frequency (daily by default; `settings set check-frequency hourly|6h|daily|weekly`), including the command, the config path, the stage path, and a digest. `schedule install` writes that timer only when the digest matches. `schedule remove` deletes that timer and no other job. This guide does not install one. The CI fixture injects the host command and does not enable a live scheduler. Approval stays manual per review: run `decide --decision approve` for a proposed plan.

## Common outcomes

To retain pinned source evidence and record rejection, use the [source review workflow](source-reviews.md). For category portfolios, original precision, and NAS budget planning, read [archival policies](archive-policy.md). Native release installers and their publication limits are in [installation](installation.md).

| Result | What to do |
| --- | --- |
| directory_not_empty | Choose an empty volume directory for `init`. Use `adopt` (upstream-verified) or `import` (local-baseline) to bring existing model folders into an initialized vault. |
| writer_busy | Let the active process finish. A filename alone does not establish an active kernel lock. |
| volume_configuration_changed | Restore the configured label/path. Relocation is not implemented yet. |
| offline or identity_missing | Reconnect the expected disk. Init never recreates a ready vault's missing volume. |
| identity_mismatch | Check the actual disk and marker. Do not copy a different disk's identity to bypass the check. |
| repository_not_found_or_private | The hub returned HTTP 401. The repository is missing or private. |
| revision_not_found | The branch, tag, or commit was not found. |
| overlapping_vault_paths | Choose separate catalog and volume directories. config check rejects this before init. |
| license_needs_review | Adoption will not store a commit whose license evidence did not match. |
| access_restricted | Choose an authorized public source supported by this prototype. |
| unreviewed or conflicting license | Inspect the original evidence. A tag alone cannot clear it. |
| notice_present | The license text matched and a NOTICE file was captured. Read that file. It is not a match and not a conflict. |
| invalid_range or invalid_checkpoint | The ranged transfer or its saved checkpoint failed validation. Inspect the pinned identity and stage before retrying the granted plan. |
| grant_blocked | The review has a blocker (license, layout, size, or space); fix it and propose again. |
| proposal_rejected | The review was rejected; propose the source again to start over. |
| stale_policy | Propose a new review using the current configuration. |
| decision_conflict | Inspect the saved final decision; it cannot be changed or reset silently. |

A terminal prints text, including `error:` and `next:` for failures. Pipes and `--json` print JSON on stdout or, for failures, on stderr. Application errors exit 1. Argument errors exit 2. Help and version are text. A preview can succeed while reporting blockers.

The [roadmap](roadmap.md) prioritizes transfer, persisted decisions, publication, and recovery. The [user experience plan](user-experience.md) covers all four user types. Read [responsibilities](notice.md) before relying on an archive.
