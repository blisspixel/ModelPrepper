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
| `max_model_bytes`, `max_run_bytes` | Positive integer payload limits. Each attempted payload counts toward the pass limit, including retries. Existing disk and UTC-week limits still apply across invocations. |

Each publisher rule reads one creation page and one modification page from Hugging Face. Both must succeed. A candidate must have a public, ungated commit and match the publisher, prefix and task. Disagreement between returned rows excludes that repository from the rule. Publisher candidates use Safetensors. Page limits can miss releases. Prefer explicit model entries for essential copies. A task tag is a discovery hint and cannot establish quality or runtime compatibility.

## Run unattended

Use your host scheduler to repeat the applied command with absolute paths. For example, run it daily after mounting the data disk, as the vault account. Set the working directory and executable path explicitly. Keep one instance per vault, allow enough time for the largest payload and retain private logs. The command itself runs once. The existing `schedule` command manages `watch` jobs only.

Each scheduled invocation with `--apply` is fresh authorization within those preferences. A pass can approve matching pending plans. The separate `watch` command still requires an existing grant. Any rejected review for the same repository suppresses automatic collection across revisions. Use the [manual review workflow](source-reviews.md) to consider exceptions. A missing or invalidated grant on an already approved review requires manual attention. Removing a rule stops future matching after the current invocation. To revoke a recorded grant, reject that review separately.

Check `results` even when the process exits unsuccessfully. Earlier seals survive a later failure. Exclusions and recorded revisions are routine skips. A declined repository, blocked review, size limit, empty discovery or failed request can produce a nonzero exit. Use `plan_id` to inspect the review and `verify-sealed` to recheck stored bytes. A repeated run can reuse staged bytes for an identical plan. Candidates beyond the attempt limit wait for another pass.

After each new seal, `keep` also pins that plan in the catalog and writes protection evidence beside the bundle. Check `protection_recorded` and `protection_sidecar_synced` on each result. If a pass stops between sealing and pinning or the sidecar cannot be written, the copy remains. Reapply `modelprepper protect --plan PLAN_ID` on the mounted volume. A skipped existing revision is never repinned automatically.

A blocked host, empty listing, access denial or missing commit never authorizes deletion. If a publisher disappears, verify the saved plan locally and copy the model, license evidence and matching runtime to independent storage. Retain the original until you have tested a disconnected restore. Even a successful archive does not trigger deletion.

No saved copies are automatically removed. When space runs short, inspect `status` and `replica-budget`. Keep a copy on an independent disk, [keep the tools](offline-tools.md) and repeat a disconnected restore drill after runtime upgrades.
