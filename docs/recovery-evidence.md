# Check recovery evidence offline

After [finding a possible replacement](recovery-candidates.md), compare the old inventory with one candidate and any saved file access observations. Use a complete inventory or a saved `resolve --json` report for each side. The repository and commit pairs must differ.

## Follow a moved file

Start without access reports to see matching candidate paths.

```text
modelprepper recovery-evidence --reference original.json --candidate replacement.json
```

Read the candidate repository, full commit and paths. If you want fresh evidence, [check access](getting-started.md#check-access-to-one-weight-file) separately for each candidate file. Save each live `scout --check --json` result under a new filename. Keep older observations for comparison. Only this separate check contacts the publisher.

```text
modelprepper recovery-evidence --reference original.json --candidate replacement.json --scout weight-access.json --scout projector-access.json --json
```

A successful exit means the evidence could be compared. A saved observation describes one point in time. It can be edited locally. Even a matching link cannot establish current access, permission to use the model, custody or successful offline operation.

## Read the report

The schema-1 JSON report groups reference files by role, SHA-256 and size. It covers weights and projectors, including optional files. Multiple paths with identical bytes and role count as one identity. A weight cannot stand in for a projector.

- `known_identities` counts distinct reference identities. Review `unknown_paths` for files with no SHA-256, including those identified only by a Git object ID.
- `matched_identities` counts identities the candidate inventory also reports. An empty `candidate_paths` array means there is no match for that identity.
- `linked_identities` counts identities with at least one matching link observation. Check every path for disagreements. For example, one linked alias and one conflicting alias count as one linked identity and one conflicting path.

Each row in `identities` lists `reference_paths` and `candidate_paths`. Each candidate path has a status and, when supplied, an observation with the date and reported access result.

| Path status | What to check |
| --- | --- |
| `unobserved` | No access report was supplied for this path. |
| `unsupported` | Scout accepts only GGUF and safetensors files. |
| `linked` | The saved link reported the expected SHA-256 and byte size. Verify actual bytes separately. |
| `identity_conflict` | The saved link reported a different digest or size. Investigate before relying on this path. |
| `gated` | The recorded request received HTTP 401 or 403. |
| `entry_missing`, `revision_missing` | The publisher reported a missing file or revision at the time of the observation. |

Use `conflicting_paths`, `unobserved_paths` and `unsupported_paths` to count these cases across the candidate paths. Review `license_evidence_changed` and `terms_files_changed` separately. An unknown terms comparison appears as null. Unchanged metadata cannot establish rights. Inspect [the complete inventories](contracts.md#compare-pinned-inventories), including supporting files and terms, before any source review.

## Input limits

Supply up to 256 regular scout files of at most 64 KiB each. The reader rejects links, reparse points, repeated targets and unrelated paths. Only conclusive live observations for an exact candidate repository, commit, path and source URL are accepted. Previews, replays, future or inconsistent timestamps and invalid status combinations fail the comparison. Each [inventory](contracts.md#compare-pinned-inventories) may contain up to 10,000 files and occupy up to 16 MiB.

The command never contacts a publisher, opens the vault, verifies file bytes or grants a transfer.
