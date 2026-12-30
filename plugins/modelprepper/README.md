# ModelPrepper skills

Check a local model vault or research changes in public model availability. This folder contains instructions for a compatible host. Loading it starts no services and grants no access to files, credentials or the network.

## Inspect a vault

Install [ModelPrepper](https://github.com/blisspixel/ModelPrepper) separately. Load this folder in your host and choose [modelprepper](skills/modelprepper/SKILL.md). Start with a disposable vault and ask for counts only. Keep personal inventories in a trusted local session with networking disabled. Review the commands and paths the host may access.

If you want read-only MCP reports, configure the host separately to run `modelprepper mcp --config FILE` with an absolute path to the intended vault configuration. Leave unrestricted shell tools disabled. The server does not approve, download, delete or share models. The host controls what it does with responses.

## Research public releases

In a separate session, choose [modelprepper-news](skills/modelprepper-news/SKILL.md). Give the host a task, date range and public sources. Leave vault and credential access disabled. Request dated evidence for each suggestion. Review model identities, terms and storage requirements separately before collecting anything.

The [MIT license](LICENSE) applies to this plugin. Models have their own terms.
