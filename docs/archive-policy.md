# Personal archival policies

This is a product and engineering contract for collection maintenance. `collection preview` can list an explicit shared file. `collection store` can write that list into the catalog. `collection list` can page the stored names and does not rank them. `collection remove` deletes that stored name and does not delete archived revisions. `collection custody` counts catalog rows with the same repository and revision text and does not hash or download them. A 40-character lowercase hex revision is labeled `commit`. Any other accepted revision is labeled `name`. The label is not a resolution. When every matching manifest records `size_bytes` and those totals agree, the report shows that sum. A missing manifest or disagreeing totals stay unmeasured. `collection custody` charges a written category ceiling only when every entry that names it has `measured_bytes`. The same measured total can count toward each category that entry names. An unmeasured entry is left out, a partial sum is not reported, and no size is invented. Preview, store, and show still leave `applied` false. `discover` searches the reviewed source catalog for an explicit role, status, or source id. Matches stay in catalog order. It does not rank them, contact a network, or approve a transfer. The `[discovery] enabled = false` sketch is not a command. `collection select` keeps stored entries whose category, representation, or evaluation text matches exactly. Stored order is kept. `evaluation_value` is not a score, and `ranked` stays false. `verify-sealed` hashes one custody plan with the existing file hash. A directory symlink is not followed. Other plans are not read. `collection custody` does not become a rehash. Nothing is downloaded. `collection export` writes that stored list to a new schema 1 file and does not change the catalog. `collection diff` compares one schema 1 file with the stored list and does not change either. Current commands still cannot download or maintain a collection end to end. See [implementation status](implementation-status.md). `collection custody` lists the matching plan ids in plan id order. A replica row is not listed. Nothing is dropped or merged. Each listed plan names its stored volume and its own manifest total when that manifest parses. Disagreeing plans stay listed. Nothing is retired. Each listed plan counts replica rows with that plan id. Other entries in the same stored list that name this repository and revision as a declared base are counted as dependents. A replica row is not a custody plan. Counting them does not retire a copy. Each entry names why it is not retired. No sealed copy, the last sealed copy, and declared dependents are named when they apply. Retirement is not approved, and nothing is retired.

## The archive you actually want

An owner should be able to say: "Use up to 500 GB on this disk to retain publisher-original coding and vision models, plus selected modified variants. Prefer strong documented results, preserve earlier copies, and tell me when a new original will not fit."

The same policy scales to a 2 TB NAS. Disk capacity, the portion assigned to ModelPrepper, free-space reserve, transfer allowance, and replica targets are separate settings. A 2 TB device does not imply 2 TB of available archival space.

Explicit selections work without discovery, a leaderboard, or an agent. A collection remains understandable after the recommendation service disappears.

## Originals before derivatives

Default archival priority is the publisher's original release, including its actual tensor precision and required assets. FP16 and BF16 originals preserve information that a lossy quantization cannot restore. If the original is FP8 or mixed precision, retain that original rather than fabricating a larger "full precision" copy by upcasting it.

Store a quantization, fine-tune, merge, adapter, or abliterated release as a separate artifact. Record its declared base, exact base revision when established, conversion or training provenance when available, and missing evidence. A variant's existence does not prove that its base is preserved. `collection preview` can record `base_repo` and `base_revision` from the file. It leaves `base_preserved` false and does not fetch that base. A repeated established base is listed and `deduplicated` stays false. Conversion provenance and missing evidence stay outside this preview. A model described as uncensored has an attributed description, not a verified behavioral guarantee.

The planner offers three explicit representation policies:

| Policy | Behavior when the original does not fit |
| --- | --- |
| Original required | Defer the candidate and show the additional capacity required. |
| Original preferred | Offer a clearly labeled derivative as a separate decision; never substitute silently. |
| Selected derivative | Preserve the user's chosen artifact and report any missing original or base. |

A collection entry may record one of these three names. `collection preview` shows that name, or null when the file leaves it out. It does not defer a candidate, offer a substitute, or reserve bytes.

Publisher-original status needs evidence. A filename, repository name, or model-card dtype claim alone is insufficient. Qualification must check bounded safetensors headers, dtype/shape declarations, shard closure, source identity, and captured publisher evidence without executing repository code. Current inspection does not verify tensor headers or establish that every selected file is original precision.

For scale, 40 billion two-byte parameters alone occupy about 80 GB before supporting files. A 500 GB budget cannot hold every frontier original. Mixture-of-experts storage follows all stored expert parameters, not just the number active during inference. Plans use actual file sizes, not parameter-count estimates, for admission.

## Preparedness portfolio

The owner's December 2026 target is a useful local reserve if models disappear from a publisher or host. Preserve a family as separately identified artifacts rather than one moving name:

| Portfolio role | Retain | Evidence needed |
| --- | --- | --- |
| Archival original | Publisher release at original available precision, including large versions when capacity permits | Exact publisher commit, all required shards, original license/notice and supporting assets. Do not infer precision from the name. |
| Practical local copy | Explicitly selected quantization or smaller release suitable for the operator's hardware | Exact derivative commit/files, conversion lineage, tokenizer/template/projector dependencies and a separately observed offline task. |
| Selected behavioral derivative | Owner-selected abliterated, uncensored, fine-tuned or merged release | Exact derivative and base identities, attributed method and evaluation claims, rights and separate runtime evidence. Preserve the original independently. |
| Independent recovery copy | Verified replica on a separate failure domain plus portable records | Rebuild and full verification with the original catalog and publisher unavailable. |

One vault holds these roles together under one quota. The vault default profile keeps archival originals. A practical local copy is a separate watch or review with `profile = "selected-gguf-v1"` and the exact quant named in `select` (or `propose --profile selected-gguf-v1 --select <path>`); it is reviewed, approved and sealed on its own, in its own folder. See [getting started](getting-started.md#keep-a-practical-gguf-copy-beside-the-originals) and [contracts](contracts.md).

This table is a selection requirement, not automatic portfolio support. One artifact may fill several roles, but distinct representations consume distinct bytes. The archival original can be valuable even if the current machine cannot load it. A practical copy needs measured hardware fit; a smaller file alone is insufficient. The first portfolio should cover general text, coding and reasoning, then add desired modalities as their dependency profiles qualify. Record capability regressions as well as gains. Never treat reduced refusal behavior as proof of improved reasoning, accuracy or task quality.

Research leads include [Pliny's Hugging Face profile](https://huggingface.co/pliny-the-prompter), which links the requested `elder_plinius` account and GitHub identity, and the [OBLITERATUS model organization](https://huggingface.co/OBLITERATUS/models). Its recently published [Inkling derivative card](https://huggingface.co/OBLITERATUS/Inkling-2-Mini-OBLITERATED) is an example candidate, not a recommendation or approved plan. [OBLITERATUS source](https://github.com/elder-plinius/OBLITERATUS) describes an abliteration toolkit under AGPL-3.0. Retaining a published derivative does not require installing that toolkit or converting a model. Toolkit licensing and each model's licensing are separate. ModelPrepper does not execute the toolkit, model-card instructions or social posts.

The X profile was inaccessible through the research browser on December 2, 2026. The linked primary repositories and model cards were readable. Social activity can nominate candidates but cannot establish provenance, takedown risk or a benchmark result. Capture the exact card/evaluation snapshot and commit before selection. A repository tagged GGUF may contain only quantized derivatives; a model-family label alone does not identify an archival original.

## Categories and filters

Collections can target several independent dimensions:

| Dimension | Examples |
| --- | --- |
| Task | General text, coding, reasoning, image-to-text, image generation, video generation, speech, embeddings. |
| Release kind | Base, instruction-tuned, reasoning, fine-tune, merge, adapter, quantization. |
| Provenance | Publisher original, documented derivative, unknown lineage. |
| Owner preference | Explicit publishers, languages, architectures, card terms, declared uncensored or abliterated variants. |
| Evidence | Allowed license, complete dependency inventory, known precision, dated independent evaluation. |
| Resource bounds | Per-revision bytes, category ceiling, replica cost, transfer period, free-space reserve. |

Task metadata is a discovery hint. Each layout still requires its own preservation adapter and dependency closure. Video and diffusion families can depend on multiple repositories, text encoders, VAEs, processors, or custom pipelines. Until that closure is supported, show unsupported_layout rather than claiming a complete archive.

Owner-selected terms carry no centrally supplied political category list. Changes in access are events to record, not a reason to delete local copies or infer why a government or publisher acted.

## Ranking evidence

Model hosts, mirror recovery, and adapter qualification are covered separately in the [source catalog](model-sources.md). A discovery/ranking provider does not automatically become a trusted download source.

Hugging Face model cards support task metadata and structured evaluation results, including self-reported results. Treat these as attributed claims and preserve their source. See the [Hub model-card documentation](https://huggingface.co/docs/hub/en/model-cards).

Evaluation sources are optional, replaceable adapters. For each observation retain provider, retrieval time, benchmark name/version, score direction, evaluated model identity, precision, prompting/harness settings when available, and limitations. If a score cannot be connected to an exact downloadable revision, display that uncertainty instead of transferring the score to a similarly named release.

The [EleutherAI evaluation harness](https://github.com/EleutherAI/lm-evaluation-harness) is one source of reproducible language-model evaluation methods. [Artificial Analysis documents its intelligence methodology](https://artificialanalysis.ai/methodology/intelligence-benchmarking) and a separate [openness methodology](https://artificialanalysis.ai/methodology/openness-index). These are reference sources, not required dependencies, endorsed model lists, or permission to scrape their services. Verify each adapter's access and data terms before implementing it.

Compare like measurements. Text scores do not rank video models. Results for a hosted model, a different quantization, or a different harness do not establish the preserved artifact's score. Popularity and download counts are separately labeled signals, not substitutes for capability, openness, or rights.

Keep a dated ranking snapshot with each selection explanation. If the source fails, retain the last snapshot with a stale label and continue explicit watches. Incomplete scans never imply disappearance. A changed ranking never evicts an archived revision automatically.

## Bounded portfolio selection

Use a deterministic, inspectable selection algorithm before an optional agent. It should:

1. Reserve space for explicitly pinned, protected bundles and required in-flight operations.
2. Deduplicate identical candidate identities across categories without inventing physical deduplication savings.
3. Apply access, rights, layout, dependency, and per-revision gates.
4. Include original representations and dependencies in the candidate's true cost.
5. Allocate owner-defined category ceilings or minimum coverage goals, then apply a documented stable order within each category.
6. Prefer missing capabilities, confirmed originals, and independent replicas according to explicit priorities; use immutable identity as a final tie-breaker.
7. Report selected, deferred, unsupported, and awaiting-review candidates with reasons and the unused budget.

Category membership may overlap. Reports distinguish category attribution from physical bytes so one model is not charged twice to the same disk. A collection custody charge can count one measured total toward each named category. That count is not a second copy on disk. Replica copies, staging, and independently stored derivatives do consume additional physical capacity. NAS RAID is not an independent second copy.

Recompute after every completed reservation or admission change. Concurrent jobs must not each spend the same free bytes. Report policy ceilings separately from a filesystem quota: current configuration is not an OS-enforced quota. `budget` and `kit` compare pinned inventory sizes with `max_stored_bytes` and leave `workspace_bytes` null. They do not reserve bytes, track occupancy, or enforce category ceilings. A collection may record one byte ceiling for each kit slot. An entry may name one or more of those slots. `collection preview` shows both and does not charge the ceiling or reserve bytes. An entry may record an evaluation source, name, and value. The preview does not rank by that text. An entry may state that evidence is present or missing. The preview does not open files to check that statement. An entry may name a provenance statement. The preview does not verify it. `collection store` keeps that statement unverified, and `collection show` reads the stored list back. `collection remove` deletes that stored name and does not delete archived revisions. `collection custody` counts catalog rows with the same repository and revision text and does not hash or download them. A 40-character lowercase hex revision is labeled `commit`. Any other accepted revision is labeled `name`. The label is not a resolution. When every matching manifest records `size_bytes` and those totals agree, the report shows that sum. A missing manifest or disagreeing totals stay unmeasured. `collection custody` charges a written category ceiling only when every entry that names it has `measured_bytes`. The same measured total can count toward each category that entry names. An unmeasured entry is left out, a partial sum is not reported, and no size is invented. Preview, store, and show still leave `applied` false. `discover` searches the reviewed source catalog for an explicit role, status, or source id. Matches stay in catalog order. It does not rank them, contact a network, or approve a transfer. The `[discovery] enabled = false` sketch is not a command. `collection select` keeps stored entries whose category, representation, or evaluation text matches exactly. Stored order is kept. `evaluation_value` is not a score, and `ranked` stays false. `verify-sealed` hashes one custody plan with the existing file hash. A directory symlink is not followed. Other plans are not read. `collection custody` does not become a rehash. Nothing is downloaded. `collection export` writes that stored list to a new schema 1 file and does not change the catalog. `collection diff` compares one schema 1 file with the stored list and does not change either. `collection custody` lists the matching plan ids in plan id order. A replica row is not listed. Nothing is dropped or merged. Each listed plan names its stored volume and its own manifest total when that manifest parses. Disagreeing plans stay listed. Nothing is retired. Each listed plan counts replica rows with that plan id. Other entries in the same stored list that name this repository and revision as a declared base are counted as dependents. A replica row is not a custody plan. Counting them does not retire a copy. Each entry names why it is not retired. No sealed copy, the last sealed copy, and declared dependents are named when they apply. Retirement is not approved, and nothing is retired.

## Latest without losing history

"Latest" means a tracked source reference last successfully resolved at a stated time. Preserve the exact commit. A changed branch creates a new proposal; it never mutates the previous bundle.

Retain old sealed revisions by default. A full archive pauses new admission and explains the choices: add capacity, change priorities, explicitly select a derivative, or review a pruning plan. New data must be verified and durably published before any separately authorized retirement. Never delete the only verified copy to make room for an unverified replacement.

Future retention rules need protected pins, minimum verified-copy counts, explicit grace periods, byte savings, and a preview of affected identities. Pruning is a separate operation with its own approval, recovery design, and tests. Ranking updates cannot authorize it.

## Optional agents

These are design requirements. The current headless workflow uses explicit reviews and one-pass watches. A provider cannot run or spend from a configuration example. See the [headless Linux runbook](headless-linux.md).

An agent may translate a request into a draft policy or suggest candidates from bounded saved metadata. Show the filters and ranking sources it selected before saving the policy. Its output is untrusted data subject to the same strict parser and deterministic planner.

The agent has no credentials, arbitrary URL fetcher, shell, filesystem writer, approval authority, or ability to prune. Repository descriptions cannot expand its tools or override owner settings. Preserve the draft, explanation, model/version when used, and final owner-reviewed policy so decisions remain reproducible without the agent.

## Preparedness acceptance drills

- Resolve a watched branch, preserve it, then simulate source removal. Existing bundles remain intact and independently inspectable.
- Disconnect the hub and ranking services. Local inventory, full verification, replicas, and reconstruction still work.
- Fill a test allocation. A new original is deferred with an exact explanation; no silent downgrade or deletion occurs.
- Lose the catalog. Rebuild from documented manifests and expose conflicting or incomplete evidence.
- Corrupt a replica. Verification detects the damage, and repair uses a verified identity rather than a moving branch.
- Unplug a NAS or removable disk. No empty mount directory is adopted, and reservations retain the expected disk identity.
- Inject hostile card text and inconsistent leaderboard names. They cannot authorize a transfer, run code, or misattribute evaluation results.

These are release gates for maintenance and discovery, not claims about the current prototype. Priority and persona mapping are in [user experience](user-experience.md) and the [roadmap](roadmap.md).
