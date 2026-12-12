# Interfaces

The executable implements config init/check, init with an existing config, offline status, resolve for public models, plan against an untrusted local inventory, `fetch` for one granted revision, `watch` for one pass over configured watches, `schedule` preview/install/remove for one timer at the configured check frequency, `settings` and `settings set`, and offline `replica`, `rebuild`, and `import`. Resolve fetches bounded metadata and license evidence. `fetch` downloads one granted plan. `watch` can download a newly resolved revision, and only when that plan already has a current grant and the UTC-week byte ceiling still has room. `decide --decision approve` records that grant. See [contracts.md](contracts.md). The table below describes the target interface; commands that are not implemented, and broader behavior, remain proposed. The implemented watch command is `watch --config --stage`. `watch add`, `watch list`, and `watch remove` are not implemented. The implemented schedule commands are `schedule preview`, `schedule install --preview`, and `schedule remove`. The implemented collection commands are `collection preview --file`, `collection store --config --file`, `collection list --config`, `collection show --config --name`, `collection remove --config --name`, `collection custody --config --name`, `collection export --config --name --output`, and `collection diff --config --file`. They do not resolve or download entries. `discover --file` searches the reviewed source catalog and does not rank, download, or approve. `collection select --config --name --file` keeps stored entries by exact text and does not rank them. `verify-sealed --config --plan` hashes one custody plan and does not download it. A directory symlink is not followed. Watches are entries in the config file.

The [headless Linux deployment profile](headless-linux.md) uses the existing CLI. A persistent worker, policy admission and recommendation providers remain future interfaces.

## CLI

| Command | Behavior | Source network? |
| --- | --- | --- |
| init | Create validated config, local catalog, and adopt volume. | No |
| doctor | Check local paths, permissions, schemas, filesystem support. | Only explicit source check |
| watch add/list/remove | Manage preservation targets; removal retains copies. | No, resolution happens in plan |
| plan | Resolve watches and produce immutable plans. | Yes |
| decide | Approve or reject an existing plan id. | No |
| pull | Run approved queued transfers or resume jobs. | Yes |
| status | Inventory, jobs, space, replicas, readiness. | Only explicit source check |
| verify | Quick metadata or full payload check. | No |
| repair | Plan recovery from replicas or pinned source. | Only explicit source recovery |
| replica | Copy, rehash, and record a second volume copy. | No hub access |
| export/import | Portable bundles and inspected adoption. | No |
| catalog backup/recover | Consistent snapshot or new catalog from manifests. | No |
| volume add/list | Adopt storage and show availability. | No |
| schedule preview/install/remove | Manage requested native OS jobs. | No |
| mcp | Optional local adapter to application commands. | Only delegated source operations |

Every mutating operation supports an inspectable plan where meaningful. JSON output is a versioned contract. Progress goes to stderr so stdout remains parseable. No interactive prompts occur in scheduled/noninteractive commands; ambiguous decisions stay pending.

Document stable reason codes and exit semantics in M0. Expected no-work conditions are successful outcomes with reason codes; damaged files and invalid configuration are nonzero failures.

## Configuration sketch

Illustrative future configuration. The current validator accepts only the subset in [examples/config.toml](../examples/config.toml). The implemented file profiles are `publisher-safetensors-v1` and `selected-gguf-v1`, and `include_gguf` stays false. A `[[watches]]` entry may also name its own `profile` and `select` list; see the commented watch in that example. The `[discovery]` and `[worries]` sections below are not implemented. `discover` reads a separate constraint file and does not read this config:

```toml
schema_version = 1
catalog_path = "C:/ModelVault/catalog"

[licenses]
allow = ["mit", "apache-2.0"]

[storage]
default_volume = "home-disk"
max_stored_bytes = "500 GB"
min_free_bytes = "20 GB"

[transfer]
max_transfer_bytes_per_period = "5 TB"
period = "utc-week"
max_parallel_files = 2

[approval]
mode = "manual"

[files]
profile = "publisher-safetensors-v1"
include_repo_code = false
include_gguf = false

[[volumes]]
label = "home-disk"
path = "E:/Models"

[[watches]]
source = "huggingface"
repo_type = "model"
repo_id = "HuggingFaceTB/SmolLM2-1.7B-Instruct"
revision = "main"
update_policy = "propose"

[discovery]
enabled = false

[worries]
order = ["category_pressure", "publisher_gone", "host_dependency"]
narrative = "Keep useful published models that may become harder to obtain."

[worries.signals.category_pressure]
card_terms = []
```

Replace paths for your OS. Tokens come from explicitly selected environment or OS credential sources, not config, command-line arguments, or manifests.

The volume label is user-facing. volume.json UUID is the identity. Automatic rules require a separate explicit rule with source, license, profile, and size bounds; a size threshold alone is insufficient.

## Scheduling

`collection preview` lists explicit entries from a local TOML file. An entry may name a representation, kit slots, and a declared base, and the file may name a category ceiling. The preview records them and an evaluation attribution. It does not apply the name, charge the ceiling, rank by the attribution, check an evidence statement, or verify a provenance statement. It does not preserve the base. A repeated declared base is listed and not merged. It does not resolve revisions or start a download. `collection store` writes the parsed list into the catalog and `collection show` reads it back. `collection list` pages the stored names in name order and does not rank them. `collection remove` deletes that stored name and does not delete archived revisions. `collection custody` counts catalog rows with the same repository and revision text and does not hash or download them. A 40-character lowercase hex revision is labeled `commit`. Any other accepted revision is labeled `name`. The label is not a resolution. When every matching manifest records `size_bytes` and those totals agree, the report shows that sum. A missing manifest or disagreeing totals stay unmeasured. `collection custody` charges a written category ceiling only when every entry that names it has `measured_bytes`. The same measured total can count toward each category that entry names. An unmeasured entry is left out, a partial sum is not reported, and no size is invented. Preview, store, and show still leave `applied` false. `discover` searches the reviewed source catalog for an explicit role, status, or source id. Matches stay in catalog order. It does not rank them, contact a network, or approve a transfer. The `[discovery] enabled = false` sketch is not a command. `collection select` keeps stored entries whose category, representation, or evaluation text matches exactly. Stored order is kept. `evaluation_value` is not a score, and `ranked` stays false. `verify-sealed` hashes one custody plan with the existing file hash. A directory symlink is not followed. Other plans are not read. `collection custody` does not become a rehash. Nothing is downloaded. `collection export` writes that stored list to a new schema 1 file and does not change the catalog. `collection diff` compares one schema 1 file with the stored list and does not change either. Storing does not apply those fields. Ranking is not implemented. `collection custody` lists the matching plan ids in plan id order. A replica row is not listed. Nothing is dropped or merged. Each listed plan names its stored volume and its own manifest total when that manifest parses. Disagreeing plans stay listed. Nothing is retired. Each listed plan counts replica rows with that plan id. Other entries in the same stored list that name this repository and revision as a declared base are counted as dependents. A replica row is not a custody plan. Counting them does not retire a copy. Each entry names why it is not retired. No sealed copy, the last sealed copy, and declared dependents are named when they apply. Retirement is not approved, and nothing is retired.

`schedule preview` shows the command, absolute config path, absolute stage path, working directory, timezone, and removal command. It changes nothing. `schedule install` writes the unit and enables that timer only when `--preview` is the digest of that text. `schedule remove` disables and deletes only the ModelPrepper timer. The timer runs `watch` once and exits. It does not call `decide`. systemd and Task Scheduler use Monday 00:05 UTC. launchd converts Monday 02:05 UTC to the host's local weekday, hour, and minute at preview/install time so the trigger lands inside Monday UTC across +-1 hour DST transitions. The byte ceiling stays the configured UTC-week cap. CI injects the host runner and does not enable a live timer.

## MCP

Implement only after the CLI and recovery contracts pass. stdio is the first transport. Confirm the supported [MCP specification](https://modelcontextprotocol.io/specification/latest) and [Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) at that milestone.

Read tools expose status, plans, volumes, and jobs. Mutation tools decide an existing plan or queue approved work. An agent cannot invent download URLs or bypass the planner. It may add a watch only through the same validation as CLI, when authorized.

MCP queues persistent work; the CLI worker or OS scheduler owns transfers. Disconnecting a client does not delete queued jobs or mark unfinished work complete. Do not spawn untracked background children to simulate durability.

Remote HTTP access is deferred until an explicit authentication/TLS/origin design exists. Localhost binding is not a remote-access solution.

## Agent package

An optional package may provide instructions and MCP configuration following the [Agent Plugins specification](https://agent-plugins.org/specification). Validate the exact supported format when implemented.

Instructions require reading status and the concrete plan before decisions. Prior user authorization may establish approval scope; do not repeatedly request permission already granted. Vault data is user-owned storage, never disposable plugin state.
