# Check which capabilities have a complete local recipe

Use `survival` to compare up to 32 local recipe and model-root pairs. Choose alternatives you would accept for the same work. The command groups exact capability IDs. It cannot judge model quality, memory fit or whether two text models answer the same questions well.

## Start with a local example

From the source checkout, try the small example.

```text
modelprepper survival --recipe examples/recipe.json --path examples/readiness
```

The example names a runtime package. Its files are absent from the recipe, so text generation is blocked even when the model files match. See [readiness](implementation-status.md) for supported profiles.

## Check shared storage

Suppose two model copies use one runtime on a third disk. Compare them in a single pass.

```text
modelprepper survival --recipe first.json --path models/a --runtime-root tools --domain disk1:tools --recipe second.json --path models/b --runtime-root tools --domain disk2:tools --full-hash --json
```

- Repeat `--recipe` and `--path` in matching order. Copy numbers start at 1 and refer to input pairs. A duplicate recipe digest with the same roots is refused.
- With no `--runtime-root`, each retained runtime lives under its model root. If supplied, give one runtime root per recipe declaring a retained runtime, in order. Skip named and remote runtimes.
- Either omit all domains or supply one per recipe. Use a single label for a shared root and `MODEL:RUNTIME` for separate roots. Use the same label on both sides when a single failure would take both offline. Labels are case-sensitive ASCII letters, digits, dots, underscores or hyphens, up to 64 characters each.
- Choose one failure scenario per run. For example, label disks first, then rerun with host names. Two VM disks on one storage pool should share the pool label in a pool-loss test. The command checks for conflicting labels on the same resolved root or retained path. It cannot detect every alias, hard link, nested mount or shared storage device.
- The default preflight leaves files over 2 MiB unverified. Use `--full-hash` to read them. A shared runtime can be read more than once. Plan for the I/O cost.

If both alternatives are complete, losing either model disk alone leaves the other. Losing the tools disk breaks both. The report lists `tools` under `single_points_of_failure`. An empty list means no one declared label breaks all complete alternatives. A null value means labels are absent or no complete alternative exists. Inspect `complete_copies` first.

## Read the evidence

A complete entry requires capability closure and matched integrity, a retained and matched runtime, compatible OS and architecture, and declared matched rights. An unresolved base, missing shard, unverified weight or unsupported runtime prevents that conclusion. Check each nested `preflight` for diagnostics and prior drill status. `prior_task_passes` includes only the capability named in a still-applicable task pass under the default readiness policy. Use `readiness` separately for pinned keys, signature policy and log verification.

A failed prior task can still have all files present. Treat it as a reason to investigate before relying on the recipe. Neither file checks nor a prior pass demonstrate a fresh offline run. Restore to a clean target and exercise a reviewed task with caches empty and networking disabled.

The `runtime_gaps` list groups missing or damaged retained runtimes by declared SHA-256 and length. Inspect `matching_runtime_copies` for another checked copy. Review terms and compatibility before restoring anything. A detected Git LFS pointer needs a real payload and corrected recipe evidence. Named packages, URLs, detected runtime pointers and files awaiting a full hash are excluded from this estimate. Check [replica budget](replica-budget.md) separately for catalog storage costs.

The command reads local recipes and files only. It never launches the runtime, changes a vault, approves a transfer or issues a new drill receipt. A valid report succeeds even when every capability is blocked. Invalid inputs fail the comparison. Treat JSON reports as private since they include recipe metadata and historical observations.
