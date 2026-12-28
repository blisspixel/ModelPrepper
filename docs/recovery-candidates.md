# Find recovery candidates offline

Use `recovery-candidates` to compare several saved inventories after a repository changes name, moves files or stops responding. Save complete [pinned inventories](contracts.md#compare-pinned-inventories) while you still have access. Each input can be a raw inventory or a saved `resolve --json` report.

```text
modelprepper recovery-candidates --reference old-a.json --reference old-b.json --candidate mirror.json --candidate newer.json --json
```

Each reference describes the files you are looking for. Each candidate describes a possible source. The command reads local metadata only. It does not fetch model files, open a vault, check access or grant permission to transfer anything.

## Read the coverage for each reference

A match requires the same role, SHA-256 and byte size. Every weight and projector path counts, including optional files. Identical copies within one role count once. The same bytes reported as a weight and a projector count separately. A Git object ID or absent digest leaves the path unknown.

| `coverage` | Meaning |
| --- | --- |
| `single_pin` | At least one candidate reports every weight and projector identity for this reference. Check `full_candidates` for all such pins. |
| `split_pins` | The candidates collectively report every identity. No single candidate reports them all. |
| `missing` | At least one known identity has no match. |
| `unknown` | At least one reference path lacks SHA-256. This takes precedence even if known identities are missing. Check `unknown_paths` and compare `matched_identities` with `known_identities`. |
| `no_payload` | The reference has no weight or projector paths. |

A successful command means the inputs could be compared. Even `single_pin` can describe a gated or private repository. It says nothing about other files, including tokenizers, configuration or terms. It cannot show that a model will run.

## Follow a match

The schema-1 JSON report sorts `references` and `candidates` separately by case-preserving normalized repository name and commit. All indexes start at zero and refer to those sorted arrays. Each reference has a `source` with the reported pin, license and access flags. Each candidate provides those fields directly.

1. Read `full_candidates` for candidate indexes or `partial_candidates` for indexes and counts of matching identities. A candidate matching all known identities of an `unknown` reference is still partial. Candidates with zero matches are omitted from both lists.
2. Find the reference index in the `references` locations of each relevant row in `identities`. Each location has an `index` and `paths`. The row's `candidates` locations give the corresponding new paths. An empty candidate list means no supplied inventory matched that identity.
3. [Check file access](getting-started.md#check-access-to-one-weight-file) at the exact candidate commit. Review the terms and full file selection separately before considering a transfer. Verify actual bytes before relying on a copy.

For a [single-role lookup](contracts.md#locate-weights-across-saved-inventories), use `locate-weights`.

## Input limits

Supply 1 to 64 references and 1 to 64 candidates. The combined limit is 50,000 file entries across all roles. Each input may contain up to 10,000 files and occupy up to 16 MiB. The [inventory comparison checks](contracts.md#compare-pinned-inventories) apply. A repeated repository and commit pair anywhere in the batch or conflicting byte sizes for the same reported hash invalidate the whole comparison.
