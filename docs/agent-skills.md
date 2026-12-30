# Preparedness checks with an agent

Choose a question before sharing anything. A public news check needs no access to your disks. A local vault check needs no web search.

| Question | Skill | What to expect |
| --- | --- | --- |
| Which copies still depend on one disk? | [modelprepper](../plugins/modelprepper/skills/modelprepper/SKILL.md) | Local CLI reports, missing evidence and a suggested next step |
| Is a model I rely on about to disappear? | [modelprepper-news](../plugins/modelprepper/skills/modelprepper-news/SKILL.md) | Dated sources, confidence, deadlines, candidates and an offline exercise |

## Try it

Review the [plugin folder](../plugins/modelprepper) from a trusted checkout. Load that folder through a host supporting the [portable manifest](https://developers.openai.com/plugins/build/plugins) or [Claude Code plugin layout](https://code.claude.com/docs/en/plugins/manifest-reference). For example, from the repository root, start a temporary session with `claude --plugin-dir ./plugins/modelprepper`. For a [Hermes skills](https://hermes-agent.nousresearch.com/docs/user-guide/features/skills/) setup, copy the desired skill directory with its SKILL.md into your skills directory. Check discovery in your host before relying on it. For another assistant, including Dot or Grok, supply the reviewed Markdown as instructions if supported. Native integrations with those hosts have not been qualified.

The plugin contains instructions only. It installs no executable, tools, hooks, timer or server. Permissions belong to the host. Restrict the vault skill to trusted local commands. Use `--inspect-only` on `brief`, `status`, `alerts`, `cluster`, `settings` and named `add` previews with a current source build. If the flag is unavailable, use the read-only MCP tools or stop. A normal catalog open can upgrade it, so [back it up](installation.md#before-upgrading) first. Keep the news skill in a separate session with public browsing only. A cloud host may see prompts and tool results. Use a local host for private data.

> Check my existing vault offline. Which originals have no recorded backup? Are any saved access alerts unresolved? Ask before doing anything else.
>
> Look at the last seven days of public announcements about open speech models. I need offline transcription on an 8 GB laptop. Compare at most three candidates, distinguish API shutdowns from changes to weights and flag missing evidence. Do not download anything.

To repeat the second check, explicitly configure your own host and provide the previous public report for comparison. ModelPrepper has no built-in news poller, external inference or automatic recommendations. Its [publisher alerts](getting-started.md#publisher-alerts) come from local records.

## Optional read-only MCP server

MCP opens the catalog read-only. If it reports `catalog_upgrade_required`, stop the session, back up the catalog and upgrade separately. Keep `--inspect-only` on CLI reports that offer it. A normal writable open can upgrade a catalog.

For hosts that support the Model Context Protocol over stdio, `modelprepper mcp [--config FILE]` exposes a strictly read-only JSON-RPC 2.0 server backed by the same core reports as the CLI `--json` commands (`vault_brief`, `vault_status`, `vault_alerts`, `vault_settings`, `vault_protected`, `vault_cluster`, `vault_tool_links`, `vault_replica_budget`, `vault_retention_preview`, `vault_runner_handoff`, `starter_list`, `tool_guide`, and `catalog_languages`).

- The configuration path is bound once at server launch (`--config FILE` or the default config location); MCP clients cannot pass filesystem paths.
- Request lines are bounded to 64 KiB and malformed or unknown methods are rejected.
- Approvals (`decide`), collection (`keep --apply`), downloads (`fetch`, `watch`), schedule changes, settings mutations, and network requests are intentionally unavailable over MCP.
- The plugin folder remains instructions-only and never launches a server automatically; configure `command: "modelprepper"` with `args: ["mcp"]` (or `["mcp", "--config", "/absolute/path/to/modelprepper.toml"]`) explicitly in your local MCP host only if you want that host to inspect your vault.

### Choose the request format

Source builds after v0.28.0 accept [stateless stdio discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover). Include the same protocol version and client capabilities in `params._meta` on each call, including `tools/list` and `tools/call`. Discovery is optional. Check the advertised tools before calling one.

```json
{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
```

The legacy `initialize` handshake still advertises `2025-06-18`. Examples without protocol metadata use the legacy format. Both formats share the same tools, limits and vault settings.

### Estimate space for the first backup

Source builds after v0.28.0 add `vault_replica_budget`. Check `tools/list` first. Use `vault_brief` for counts alone. The [replica budget](replica-budget.md) also reveals repository names, plan IDs and volume labels to the host.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_replica_budget","arguments":{"available_bytes":2000000000000}}}
```

Use a nonnegative integer allowance after reserving space for overhead and staging. Omit `available_bytes` to estimate the payload without testing a capacity. A null `required_payload_bytes` means size evidence is incomplete. Check `originals_without_verified_replica` separately because the estimate excludes originals with a recorded but damaged or unverified replica. The tool creates no copy and cannot confirm physical independence.

### Check the host against a disposable vault

Use an isolated local host with networking disabled, a temporary empty default vault and a separate test vault. Bind the test configuration explicitly in both the CLI and the host. Never use real holdings for this exercise.

1. Prepare two tiny local originals in the test vault. Replicate one to another configured volume and verify all three copies. Record the catalog hashes of both vaults, binary and plugin versions, and host version.
2. Run `modelprepper brief --inspect-only --config FILE --json` with the test configuration. Ask the loaded skill for counts only. Compare `vault_brief` with the CLI. Both should show two originals, one without a recorded replica and no network contact. With explicit inventory permission, `vault_replica_budget` should also report one original without a verified replica.
3. Check that the host cannot switch configurations through tool arguments or invoke `keep` or `decide`. Repeat inspection on a disposable older catalog that needs migration. Expect `catalog_upgrade_required` and no writable retry. Compare catalog hashes before and after each session.

The [compiled stdio fixture](../tests/agent_plugin.rs) checks counts, refused writes, an older schema marker and unchanged catalog bytes. A passing fixture does not establish that a particular host loaded the skill, honored its permissions or kept data local. Record those observations separately.

## A starter shortlist

Pick a task you would miss. These publisher examples are starting points for evaluation. None implies imminent removal, a successful ModelPrepper review or a proven fit.

| Task | Candidate to investigate | Offline acceptance test |
| --- | --- | --- |
| Small text fallback | [Qwen3-0.6B](https://huggingface.co/Qwen/Qwen3-0.6B) | Extract three specified facts from a local note without inventing a fourth. |
| Coding assistance | [Qwen2.5-Coder-7B-Instruct](https://huggingface.co/Qwen/Qwen2.5-Coder-7B-Instruct) | Explain a known failing test in a sample project. Compare with the known cause before trusting a fix. |
| Speech recognition | [Whisper small](https://huggingface.co/openai/whisper-small) | Transcribe a familiar clip and check names and numbers. Confirm processor and runtime support separately. |

Budget for the actual files, working space, runtime and an independent copy. Memory requirements depend on format and workload. Record the revision, license evidence, tokenizer or processor, runtime version and installation dependencies. Restore on another disk and [repeat the task without network access](validation-drills.md#offline-task-and-restore). Keep a known working fallback until its replacement passes.
