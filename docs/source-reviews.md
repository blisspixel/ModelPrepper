# Durable source reviews

Source reviews connect public inspection to the local catalog. Approving one records its grant; downloads happen only through `fetch` or `watch` inside that grant.

## Preview a model offline

After setup, paste a model page URL or use `owner/model`. Keep any custom `--config` on both commands. The first command shows the requested source and destination offline. The second contacts Hugging Face to save a pinned review. Neither approves a transfer.

```text
modelprepper add https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct
modelprepper add Qwen/Qwen2.5-0.5B-Instruct --review
```

Use `--revision` for a branch, tag or commit. For a GGUF, use the repository page and name the file separately with `--select folder/model.gguf`. Repeat `--select` for additional files. Keep the same options when adding `--review`. A branch may move before review. Inspect the pinned result before deciding. A blocked route needs corrected proxy settings.

## Workflow

Initialize the vault first, then inspect and save a public source:

```text
modelprepper propose --config config.local.toml --repo Qwen/Qwen2.5-0.5B-Instruct --revision main
modelprepper proposals --config config.local.toml list --limit 20
modelprepper proposals --config config.local.toml show --plan EXACT_PLAN_ID
modelprepper decide --config config.local.toml --plan EXACT_PLAN_ID --decision reject
```

Replace EXACT_PLAN_ID with the full returned plan_id. Propose makes explicit publisher requests without downloading weights. List, show, and decide work offline. Approve with `--decision approve`. Approval records the grant and the decision together; if the review has any blocker, the destination is offline, or the policy changed, nothing is recorded and the decision does not change. Approving again refreshes a grant dropped because measured connection bounds changed; a changed policy needs a new review, and a changed disk needs the original disk. Rejecting an approved review cancels it and drops the grant. `watch` reports a rejected revision as `rejected` and fetches nothing.

Rejection retains evidence and records a final decision for that exact review. Decisions cannot reset to pending or change to another final decision. Repeated rejection retains the original decision time.

## Identity and evidence

Reviews contain the pinned commit and complete inventory, original evidence and hashes, any terms files whose text was not captured (`terms_not_captured`, omitted when empty), selected/excluded files, payload cost, minimum reserve, policy digest, vault UUID, destination UUID/label, and blockers. Creation time and observed free bytes are stored separately. Times use local-clock Unix seconds, not an external timestamp authority.

The document uses modelprepper.source-review.v1 and compact declaration-order JSON hashed with SHA-256. Sort inventory files, license paths, and evidence records first. Policy, source, evidence, destination, selection, costs, and blockers bind identity. Observation time, observed free bytes, and decision do not. A change in space sufficiency can change the captured insufficient_space blocker and produce another review.

Repeated identical inspection retains the first observation and decision. Changed plan-relevant policy (`modelprepper.policy.v2`: licenses, storage/transfer ceilings, approval mode, file profile, or default volume) produces a new identity; older reviews report `policy_current=false`, and attempted approval fails with `stale_policy`. Adding or editing `watches`, `catalog_path`, non-default `volumes`, or reserved `max_parallel_files` does not alter `policy_digest` or invalidate unrelated reviews and grants. A review saved under a watch's own file profile or `--profile`/`--select` records that profile and selection and digests the vault policy with them applied. Changing only the vault default profile does not make such a review stale, and it keeps its plan id and grant; any other plan-relevant edit above still does. See [contracts](contracts.md).

Check disk identity before and after source requests. Release the writer lock during networking, then reacquire it before saving. Missing/substituted disks block proposal creation. Saved evidence remains inspectable and rejectable while the disk is offline. Branch movement never changes a pinned review.

## Trust and catalog bounds

Only the internal resolver can create a persisted review. There is no JSON-import route. Feeding resolve output to local plan retains local_inventory_untrusted. Reviews are neither imported approvals nor sealed manifests.

Reads check document hash, strict schema, domain, vault/disk ownership, and decision consistency. This detects accidental corruption relative to the id, not a malicious writer replacing both ids and documents. Transfer authorization is independently disabled even if stored fields claim otherwise.

Catalog schema 2 adds proposals through a transaction under the writer lock. Schema 3 adds custody. Schema 4 adds one grant row per review. Schema 5 adds replicas. Schema 6 adds one `period_charges` row per plan and UTC week. Schema 7 adds the collection tables. Schema 8 adds upstream events recorded by `watch`. A stored list is not a review, a grant, or a seal. Schema 1 upgrades without changing ownership UUIDs. Unknown versions fail closed. Status can trigger migration and is not read-only. Downgrading to schema-1 software after migration is unsupported; retain independent backups before upgrades.

Documents are capped at 8 MiB. List pages contain 1 through 100 summaries in ascending id order, default 20. next_after supplies the following page's cursor. Evidence is parsed one record at a time instead of retained in the list. Separate invocations do not form a snapshot; repeat a scan if proposals change during pagination.

A grant is recorded by approval. It names that review, the measured connection bounds, the per-file staging bound, the volume UUID, and the policy digest, and it is deleted when any of those change or the review is rejected. Editing blockers cannot upgrade a review. `fetch` requires that current grant and does not change the review decision. `watch` uses the same grant. A missing or dropped grant leaves the new plan proposed and does not open a payload socket. Stored reviews keep a historical `transfer_backend_unqualified` marker so their plan ids stay stable; approval does not treat it as a blocker. The published folder is a seal only when `modelprepper-bundle.json` is present and the file hashes match. See [contracts](contracts.md), [status](implementation-status.md), and [roadmap](roadmap.md).
