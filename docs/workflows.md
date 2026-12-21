# How people use ModelPrepper

## Start with the job

| Situation | First screen or command | What matters next |
| --- | --- | --- |
| Saving a first model | New vault, then Add model | Choose a disk, preview offline and see where files will go. Review publisher evidence and costs before approving one exact selection. |
| Returning after a week | Library or `status` | Check saved items, available disks, watches and source events. Verify a copy before relying on it. |
| Restoring a machine | Open existing, then Missing catalog | Prefer the private catalog snapshot and matching configuration. Explain lost history before a bundle rebuild. Test the restored model in its runtime. |
| Managing many copies | Filter copies, Settings or CLI | Find a model by name, revision, plan or disk. Check the storage limit and free-space reserve before copying. Understand how changing policy affects grants. |
| Running a server | CLI, structured output and an optional user timer | Inspect configured watches, preview the exact job, bound transfers, record failures locally and make removal explicit. |

## One decision across interfaces

Use the Rust library for state, validation and permissions. A different client must not turn an offline preview into a network request, a saved review into a grant or a catalog record into a successful verification. Prefer a shared operation with client-specific presentation. Add equivalent offline fixtures before claiming parity.

| Operation | CLI and JSON today | Desktop today |
| --- | --- | --- |
| Local overview | `status`, `status --json` and `alerts` | Library, Refresh and Source events |
| Local tool archives | `tool-guide`, `keep-tools` and `restore-tools` with separate copy confirmations | Library, Keep tools offline and Restore tools with a separate preview for each copy |
| GGUF structure | `inspect-gguf --bundle DIRECTORY` | Verify the copy and select Inspect GGUF |
| Budget and frequency | `settings` and `settings set` | Settings, Review change, Confirm and save |
| Inspect and keep | `add`, `propose`, `decide` and `fetch` | Add model, Saved reviews and explicit actions |
| Check an existing folder | `verify-local` and `adopt` | Check against a saved review and copy matches. Moving originals stays in the CLI. |
| Register and copy | `add-volume`, `replica` and `verify-sealed` | Add backup disk, check the original, copy and verify |
| Catalog recovery | `catalog-backup` and `rebuild` | Back up catalog and preview a missing-catalog rebuild |
| Scheduled work | `schedule preview`, `schedule install`, `schedule remove` and `watch` | Configure frequency and UTC download hours, preview the proposed job and read saved access changes. Use the CLI to manage the job. |
| Discovery, news, locators, retention and links | `discover-hub`, `news-check`, `verify-locator`, `retention-preview`, `protect`, `link-tools` and `tool-links` | Bounded search and snapshot preview, local news feed check, Settings recovery locator check, Retention dry run, Pin/Unpin, and Linked tools |
| Collections and runtime readiness | `collection` and `readiness` in CLI | Planned in desktop; CLI `readiness` checks retained files offline |
| Terminal view and agent read access | `tui` (keyboard-first read-only viewer) and `mcp` (read-only stdio server) | Desktop window links the same library |
| Updates | User-run `update` and `update --check`. The default channel reads the latest stable release. | Settings checks the preview or stable channel only after you press the button, then saves a verified archive. The running program is not replaced. |

Scripts can use JSON. [Agent skills](agent-skills.md) guide local inspection, bounded hub checks, or a separate public news check. Read-only terminal inspection (`modelprepper tui`) and read-only stdio MCP (`modelprepper mcp`) share the same offline vault engine and leave write, transfer, and timer confirmation to the CLI or desktop. Never expose unrestricted command execution as an agent tool.

## Next acceptance tests

1. Show configured watches and an exact scheduler preview. Distinguish desired frequency, installed job, last observed result and actual next run. Test an outdated job after a config change, unavailable scheduler, sleeping laptop and overlapping writers. Keep enabling and removal explicit. Closing a desktop window must not silently schedule work.
2. Support a user choice to protect an exact revision before adding any retirement policy. Enforce it across clients, replicas, recovery and dry runs. Include dependencies, uncertain publisher history, missing disks and the last usable copy. Until then saved models have no automatic expiration.
3. Exercise the same vault fixtures through CLI, JSON, desktop and each new client. Compare IDs, amounts, blockers, permission checks and unchanged files after cancellation. Include keyboard navigation, large text, long paths and screen readers.
4. Keep event history local. A publisher outage, a missing revision and a transport failure have different meanings. Any external news feed would require a separate opt-in and source attribution.
