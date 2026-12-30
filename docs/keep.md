# Keep a model or follow publisher preferences

Available in source builds after v0.28.0. Use an [initialized vault](getting-started.md) with a writable destination, a staging folder, a storage ceiling, a reserve and a weekly allowance. Use the same `--config` for each command if you have more than one vault.

## Keep one model

The first command previews the request offline. The second authorizes one pass. It resolves the revision, checks the exact file selection, records a grant for an eligible review and runs the regular verified transfer. Omit `--revision` to resolve the current default branch named `main`.

```text
modelprepper keep https://huggingface.co/Qwen/Qwen3-0.6B-GGUF --select Qwen3-0.6B-Q8_0.gguf
modelprepper keep https://huggingface.co/Qwen/Qwen3-0.6B-GGUF --select Qwen3-0.6B-Q8_0.gguf --apply
```

Use a model page or `owner/repo`. Choose a GGUF path with `--select` or omit it to request publisher Safetensors. An explicit commit keeps the request reproducible. A branch can select a different commit on a later run. A recorded revision is skipped even if another representation was kept. Check the saved files before relying on a particular quantization.

## Follow preferences

Copy [keep.toml](../examples/keep.toml) outside the vault into an owner-controlled directory. Treat write access to the preferences and configuration like permission to spend your storage and network allowance. Never use a downloaded preferences file without inspecting it.

```text
modelprepper keep --preferences keep.toml
modelprepper keep --preferences keep.toml --apply --json
```

The preview checks the local rules. Publisher results, sizes and eligibility are unknown until the applied pass. The example tries a pinned GGUF first, then public embeddings from one publisher. Change or remove either list. Use at least one explicit model or publisher.

| Setting | Meaning |
| --- | --- |
| `models` | Up to 128 model requests in file order. Each has `repo` and optional `revision` and `select`. Explicit repositories take precedence over publisher matches. |
| `publishers` | Up to 16 rules. Supply an exact case-sensitive `author`, nonempty model name `prefix`, one to 16 exact `tasks` and a `limit` from 1 to 25 per window. |
| `exclude` | Up to 256 repositories to skip across revisions, matched without ASCII case distinctions. |
| `max_models` | One to 128 transfer attempts per invocation. A failed transfer counts toward this bound. |
| `transfer_slice_seconds` | Optional positive time allowance shared across transfers. Use an inbox or an explicit list pinned to 40 lowercase hex digits. Omit it to run without a slice. |
| `max_model_bytes`, `max_run_bytes` | Positive integer payload limits. Each attempted payload counts toward the pass limit, including retries. Existing disk and UTC-week limits still apply across invocations. |

Explicit requests run first. Matching publishers then take turns, one candidate per author per round. The starting author rotates by UTC day among authors with matches. Multiple rules for the same author share a turn. The rotation uses the date, so repeated passes on one day start in the same order if the matches are unchanged.

Each publisher rule reads one creation page and one modification page from Hugging Face. Both must succeed. A candidate must have a public, ungated commit and match the publisher, prefix and task. Restricted or conflicting sightings across rules exclude that repository from publisher selection for this pass. Publisher candidates use Safetensors. Page limits can miss releases. Prefer explicit model entries for essential copies. A task tag is a discovery hint and cannot establish quality or runtime compatibility.

## Scan while a download is running

A long transfer can outlast a publisher's latest releases page. Run two jobs with the same [publisher-only preferences](../examples/keep-publishers.toml). Create an empty, private directory at an absolute path outside the catalog, staging area and all vault volumes. Use a separate directory for each vault and publisher rule set. Keep explicit models in a separate pass.

```text
modelprepper keep --preferences publishers.toml --scan-to /data/inbox --apply --json
modelprepper keep --preferences publishers.toml --from-inbox /data/inbox --json
modelprepper keep --preferences publishers.toml --from-inbox /data/inbox --apply --json
```

1. Schedule the first command independently within the download window. It reads listing metadata and writes the inbox without opening the catalog, granting a review or downloading model files. Omit `--apply` to check the configuration offline.
2. The second command previews up to 128 queued repository and commit pairs in today's processing order without contacting the publisher. A queued pin is a lead. It provides no evidence that the files are still available or will fit.
3. Serialize the third command with other vault writers. It uses the saved commits even after they leave the listing. Before granting, it checks the pinned public metadata and task against the lead. Existing declines, exclusions, transfer limits and storage checks still apply.

Check `ok` alongside `inbox.queued`, `added`, `removed` and `last_scan_utc_seconds`. The timestamp records the start of the last saved scan attempt, including partial failures. A failed page can leave other publishers' results available. An absent listing leaves older leads in place. Restricted or contradictory sightings and explicit exclusions drop affected leads. These changes never delete staged or preserved files.

A consumer removes sealed, previously recorded, declined and excluded leads. Paused transfers keep their place. Failed and blocked leads move behind untried ones. Later scans can rediscover a removed lead. If saving the acknowledgement fails, retry the consumer. It checks for recorded revisions before transferring.

The inbox holds at most 4096 pins or 4 MiB. An oversized update leaves the previous snapshot intact. Drain the backlog before retrying. Keep the directory owner-controlled and dedicated to this command. Changing publisher rules or their order requires a separate inbox. Byte limits, exclusions and slice settings may change between runs. Neither job guarantees complete coverage or preservation before a takedown.

The text preview includes the exact commit so you can distinguish revisions of the same repository. For a blocked review, inspect `results[].blocked_review` in JSON. It reports the license evidence status, missing file roles in the selection, the count of uncaptured terms files and whether the review still matches current policy. A missing role describes the selected files, even if the publisher has other formats. Use the plan ID to inspect the review before changing preferences. These details grant no permission to transfer.

## Run unattended

Use your host scheduler to repeat the applied command with absolute paths. For example, run it daily after mounting the data disk, as the vault account. Set the working directory and executable path explicitly. Keep one instance per vault, allow enough time for the largest payload and retain private logs. The command itself runs once. The existing `schedule` command manages `watch` jobs only.

For a large pinned queue sharing the vault with another job, try `transfer_slice_seconds = 1800` above the first `[[models]]` table. Time starts at the first transfer checkpoint. At a request boundary after the allowance, an incomplete model reports `paused` with `staged_bytes`. A slice that expires during resolution reports `deferred_slice` before granting another eligible transfer. A pause or time deferral alone succeeds. Check `transfer_slice_reached` even when the last model finished. A running request, verification or publication can extend beyond the slice. Repeat the same pass with the same staging folder to continue. Committed segments and applicable weekly reservations survive. A retry still counts the selected payload against the new pass limit. A moving branch or live publisher page could strand a partial selection. Use an inbox for sliced publisher transfers.

Each scheduled invocation with `--apply` is fresh authorization within those preferences. A pass can approve matching pending plans. The separate `watch` command still requires an existing grant. Any rejected review for the same repository suppresses automatic collection across revisions. Use the [manual review workflow](source-reviews.md) to consider exceptions. A missing or invalidated grant on an already approved review requires manual attention. Removing a rule stops future matching after the current invocation. To revoke a recorded grant, reject that review separately.

Check `results` even when the process exits unsuccessfully. Earlier seals survive a later failure. Exclusions and recorded revisions are routine skips. A declined repository, blocked review, size limit, empty discovery or failed request can produce a nonzero exit. Use `plan_id` to inspect the review and `verify-sealed` to recheck stored bytes. A repeated run can reuse staged bytes for an identical plan. Candidates beyond the attempt limit wait for another pass.

For a new download, `keep` writes the protection sidecar before publishing the bundle. It commits custody and the pin together in the catalog. If publication succeeds but that commit fails, retain the directory. Running `fetch` with the saved valid grant can recover the pin with custody after verifying the bundle, and an offline rebuild can read the sidecar. Repeating `keep` can still require publisher access. Check `protection_recorded` and `protection_sidecar_synced` on each successful seal. A skipped existing revision is never repinned automatically. To pin an older unprotected copy, run `modelprepper protect --plan PLAN_ID` on the mounted volume.

A blocked host, empty listing, access denial or missing commit never authorizes deletion. One verified local copy is the default. If a publisher disappears, verify the saved plan locally. If you have spare space, consider backing up the model, license evidence and matching runtime on another disk. For open watch alerts, [size a subset](replica-budget.md#when-publisher-access-changes) within your spare capacity. Even a successful archive does not trigger deletion.

No saved copies are automatically removed. When space runs short, inspect `status` and `replica-budget`. [Keep the tools](offline-tools.md) and repeat a disconnected task after runtime upgrades. A second disk or [encrypted export](optional-archive.md) is optional.
