use crate::{Config, Error, Inventory, Result};

pub use crate::present::{
    clap_text as clap_error_text, columns as terminal_columns, error_text as app_error_text,
    setup_error_text,
};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum CommandOutput {
    Json(Value),
    Text { body: String, ok: bool },
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub text: bool,
    /// Set when `--json` is passed. It wins over `local list --format text`.
    pub json: bool,
    pub color: bool,
    pub stderr_terminal: bool,
    pub columns: usize,
}

impl View {
    pub fn piped() -> Self {
        Self {
            text: false,
            json: false,
            color: false,
            stderr_terminal: false,
            columns: 80,
        }
    }
}

pub fn pretty_output(flag: bool, stdout_is_terminal: bool) -> bool {
    flag || stdout_is_terminal
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
}

pub(crate) const MAX_INPUT_BYTES: u64 = 2 * 1024 * 1024;

const AFTER_HELP: &str = "\
First run:
  modelprepper setup
  modelprepper setup --budget 400GB --yes
  modelprepper status
  modelprepper add <org/model>
  modelprepper add <org/model> --review";

#[derive(Debug, Parser)]
#[command(
    version,
    arg_required_else_help = false,
    disable_help_flag = true,
    about = "Keep verified copies of open-weight models on your own disks.",
    after_help = AFTER_HELP,
    term_width = 80
)]
pub struct Cli {
    /// Indent JSON. Also used automatically when stdout is a terminal and JSON is selected.
    #[arg(long, global = true, help_heading = "Global options")]
    pub pretty: bool,
    /// Print JSON even when stdout is a terminal.
    #[arg(long, global = true, help_heading = "Global options")]
    pub json: bool,
    /// Suppress progress lines.
    #[arg(long, global = true, help_heading = "Global options")]
    pub quiet: bool,
    /// Colorize text verdicts. JSON is never colored.
    #[arg(
        long,
        global = true,
        help_heading = "Global options",
        value_enum,
        default_value = "auto"
    )]
    pub color: ColorMode,
    /// Print help.
    #[arg(short = 'h', long, global = true, action = clap::ArgAction::Help,
        help_heading = "Global options", display_order = 1000)]
    pub help: Option<bool>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum Command {
    #[command(flatten)]
    #[command(next_help_heading = "Setup")]
    Setup(SetupCommand),
    #[command(flatten)]
    #[command(next_help_heading = "Review a source")]
    Review(ReviewCommand),
    #[command(flatten)]
    #[command(next_help_heading = "Local copies")]
    LocalCopies(LocalCopiesCommand),
    #[command(flatten)]
    #[command(next_help_heading = "Preview")]
    Preview(PreviewCommand),
    #[command(flatten)]
    #[command(next_help_heading = "Watches")]
    Watches(WatchCommand),
    #[command(flatten)]
    #[command(next_help_heading = "Schedule")]
    Schedule(ScheduleCommand),
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum SetupCommand {
    /// Preview an empty vault. Create with --budget and --yes.
    Setup {
        /// New config file outside the vault. Defaults to the settings location.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Empty or new folder for models, staging and catalog. Default ~/ModelPrepper.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Storage quota such as 400GB. Required when creating a vault.
        #[arg(long)]
        budget: Option<String>,
        /// Space to keep free on this disk. Default up to 20GB, scaled to free space.
        #[arg(long)]
        reserve: Option<String>,
        /// Create only the empty vault and config. Never approve a transfer.
        #[arg(long)]
        yes: bool,
    },
    /// Create or check a vault configuration file.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Initialize the local catalog and adopt empty storage directories.
    Init {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
    /// Register an existing empty backup folder. Preview before confirming.
    AddVolume {
        /// Config of an initialized vault.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Unique disk label for replica commands.
        #[arg(long)]
        label: String,
        /// Absolute path to the empty folder on the mounted disk.
        #[arg(long)]
        path: PathBuf,
        /// Confirmation digest printed by the preview.
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Save a consistent, standalone SQLite copy of the private catalog.
    CatalogBackup {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// New snapshot file outside the catalog and managed volumes.
        #[arg(long)]
        output: PathBuf,
        /// Encrypt the snapshot using PBKDF2-HMAC-SHA256 and ChaCha20-Poly1305.
        #[arg(long)]
        encrypt: bool,
        /// Path to a regular file containing the encryption passphrase.
        #[arg(long, conflicts_with = "passphrase_env")]
        passphrase_file: Option<PathBuf>,
        /// Name of an environment variable holding the encryption passphrase.
        #[arg(long, conflicts_with = "passphrase_file")]
        passphrase_env: Option<String>,
    },
    /// Restore a saved SQLite catalog snapshot into a missing catalog directory.
    CatalogRestore {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Previously saved standalone catalog snapshot file.
        #[arg(long)]
        snapshot: PathBuf,
        /// Optional expected lowercase SHA-256 of the snapshot file.
        #[arg(long)]
        sha256: Option<String>,
        /// Path to a regular file containing the decryption passphrase.
        #[arg(long, conflicts_with = "passphrase_env")]
        passphrase_file: Option<PathBuf>,
        /// Name of an environment variable holding the decryption passphrase.
        #[arg(long, conflicts_with = "passphrase_file")]
        passphrase_env: Option<String>,
    },
    /// Inspect catalog, preserved copies, and disk identities offline.
    Status {
        /// Open the catalog read-only, refusing migrations and pending registration work.
        #[arg(long)]
        inspect_only: bool,
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
    /// Summarize local disk conditions, reviews and alerts without model names or paths.
    Brief {
        /// Open the catalog read-only and refuse migrations.
        #[arg(long)]
        inspect_only: bool,
        /// Vault configuration file.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
    /// Size optional backups offline. Give a byte allowance for suggestions when publisher access changes.
    ReplicaBudget {
        /// Vault configuration file.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Usable payload capacity after setting aside reserve and overhead.
        #[arg(long)]
        available_bytes: Option<u64>,
    },
    /// Summarize offline capability stacks and dependency gaps across preserved models.
    Cluster {
        /// Open the catalog read-only and refuse migrations.
        #[arg(long)]
        inspect_only: bool,
        /// Vault configuration file.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
    /// Preview a read-only briefing for a trusted local Ollama model.
    Explain {
        /// Vault configuration file.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Exact installed GGUF model name and tag, such as example:small.
        #[arg(long, value_name = "NAME:TAG")]
        ollama: String,
        /// Private loopback port on 127.0.0.1. No proxy or LAN addresses.
        #[arg(long, default_value = "11434", value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
        /// Send current counts and disk state to Ollama once. The server can log them.
        #[arg(long)]
        send_local: bool,
    },
    /// List unresolved publisher access changes from the local catalog.
    Alerts {
        /// Open the catalog read-only and refuse migrations.
        #[arg(long)]
        inspect_only: bool,
        /// Vault configuration file.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Return a failing exit status if any publisher alerts are open.
        #[arg(long)]
        fail_on_open: bool,
    },
    /// See every setting, or change one: settings set quota 400GB.
    Settings {
        /// Require a readable current catalog and refuse setting changes.
        #[arg(long)]
        inspect_only: bool,
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        #[command(subcommand)]
        action: Option<SettingsAction>,
    },
    /// Check GitHub Releases or install a verified native update.
    Update {
        /// Read network routing from this vault configuration.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Check for a release without downloading or modifying the binary.
        #[arg(long)]
        check: bool,
        /// Confirm installation without an interactive prompt.
        #[arg(long)]
        yes: bool,
        /// Explicit published release tag (for example v0.2.0).
        #[arg(long)]
        version: Option<String>,
    },
    /// Run a read-only Model Context Protocol (MCP) server over stdio.
    Mcp {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Print read-only MCP registration instructions for a harness (claude, codex, gemini, vscode, or generic) without editing external files.
        #[arg(long)]
        print_config: Option<String>,
    },
    /// List compiled offline languages and preview localized setup, review, and recovery notices.
    Languages {
        /// Optional BCP-47 locale override (for example `es`, `ar`, `haw`, `la`, or `en`).
        #[arg(long)]
        lang: Option<String>,
    },
    /// Launch a read-only, offline keyboard terminal view of local vault state.
    Tui {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Initial tab: overview, models, alerts, protected, retention, or tools.
        #[arg(long, default_value = "overview")]
        tab: String,
        /// Render one screen non-interactively and exit.
        #[arg(long)]
        once: bool,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum ReviewCommand {
    /// Preview a model or collection. Apply a metadata scan or collect eligible models.
    Keep {
        /// Public owner/model or official Hugging Face model page URL.
        #[arg(
            required_unless_present = "preferences",
            conflicts_with = "preferences"
        )]
        source: Option<String>,
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Branch, tag or commit for one model. Defaults to main.
        #[arg(long, requires = "source")]
        revision: Option<String>,
        /// Exact GGUF filename for one model. Otherwise use publisher Safetensors.
        #[arg(long, requires = "source")]
        select: Option<String>,
        /// Owner-controlled TOML with explicit models or publisher filters and limits.
        #[arg(long)]
        preferences: Option<PathBuf>,
        /// Scan publisher metadata into a private directory without opening the vault. Requires --apply to write.
        #[arg(long, requires = "preferences", conflicts_with_all = ["source", "from_inbox"])]
        scan_to: Option<PathBuf>,
        /// Use queued publisher pins instead of listing the hub. Recheck each pin before granting.
        #[arg(long, requires = "preferences", conflicts_with = "source")]
        from_inbox: Option<PathBuf>,
        /// Run this pass. With --scan-to, save metadata only. Otherwise approve and fetch eligible matches within vault limits.
        #[arg(long)]
        apply: bool,
    },
    /// Plan a balanced offline shortlist against the connected disk and remaining quota.
    Lineup {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Target memory for one model, such as 24GB or 128GB. Defaults to detected RAM.
        #[arg(long)]
        memory: Option<String>,
        /// Additional storage allowance, such as 20GB. Cannot override vault limits.
        #[arg(long)]
        budget: Option<String>,
        /// Include larger models for preservation on behalf of another machine.
        #[arg(long)]
        archive: bool,
        /// Include community abliterated variants for independent review.
        #[arg(long)]
        include_community: bool,
    },
    /// Preview a model offline, or show the dated starter list with --starter.
    Add {
        /// Hugging Face owner/model or official model page URL.
        #[arg(required_unless_present_any = ["starter", "packs"])]
        source: Option<String>,
        /// Existing vault configuration file. Starter and pack suggestions repeat this argument.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Branch, tag, or commit to inspect.
        #[arg(long, default_value = "main")]
        revision: String,
        /// Choose the GGUF profile by naming a relative GGUF path. Repeat as needed.
        #[arg(long = "select")]
        select: Vec<String>,
        /// Contact Hugging Face for metadata and terms. Never approve or fetch weights.
        #[arg(long, conflicts_with = "starter")]
        review: bool,
        /// Preview a named source offline without catalog migration or registration.
        #[arg(long, conflicts_with_all = ["review", "starter", "packs"])]
        inspect_only: bool,
        /// Show the dated offline starter list with local hardware and disk fit.
        #[arg(long, conflicts_with_all = ["source", "review", "select", "revision", "packs"])]
        starter: bool,
        /// Show dated hardware-tiered offline capability packs without approving downloads.
        #[arg(long, conflicts_with_all = ["source", "review", "select", "revision", "starter"])]
        packs: bool,
    },
    /// Resolve a public model to a pinned commit and inspect its license evidence.
    Resolve {
        /// Read network routing from this vault configuration.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Hugging Face repository id or official hub URL.
        #[arg(long)]
        repo: String,
        /// Branch, tag, or commit to resolve.
        #[arg(long, default_value = "main")]
        revision: String,
    },
    /// Preview a directory of publisher scans. Only --check contacts the Hub.
    DiscoveryRefresh {
        /// Directory of AUTHOR-created.json and AUTHOR-modified.json snapshots.
        #[arg(long)]
        baseline: PathBuf,
        /// Fresh run directory. Never replace earlier files.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Repeat the saved author queries and save snapshots and differences.
        #[arg(long, requires = "output")]
        check: bool,
        /// Combine changes across scan windows and save monitor.json when checking.
        #[arg(long)]
        monitor: bool,
        /// Exit unsuccessfully on monitored events, keeping the completed run.
        #[arg(long, requires_all = ["monitor", "check"])]
        fail_on_change: bool,
        /// Exit unsuccessfully on a new gated or private flag between agreeing windows.
        #[arg(long, requires_all = ["monitor", "check"])]
        fail_on_restriction: bool,
        /// Exit unsuccessfully on partial coverage, keeping the completed run.
        #[arg(long, requires_all = ["monitor", "check"])]
        fail_on_partial: bool,
        /// Exit unsuccessfully on a zero-row scan in the latest run or preview.
        #[arg(long)]
        fail_on_empty: bool,
        /// Use this configuration for network routing when checking.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Trace changes and gaps across saved publisher scans offline.
    DiscoveryHistory {
        /// Named scan directories, oldest first. Repeat 2 to 32 times.
        #[arg(long = "scan-dir", required = true)]
        directories: Vec<PathBuf>,
    },
    /// Report latest publisher changes across saved scan windows offline.
    DiscoveryMonitor {
        /// Named scan directories, oldest first. Repeat 2 to 32 times.
        #[arg(long = "scan-dir", required = true)]
        directories: Vec<PathBuf>,
        /// Return a nonzero status when events are present.
        #[arg(long)]
        fail_on_change: bool,
        /// Inspect this catalog for recorded reviews and originals for affected repositories.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Return a nonzero status for any event on a recorded repository.
        #[arg(long, requires = "config")]
        fail_on_recorded_change: bool,
        /// Return a nonzero status on a new gated or private flag between agreeing windows.
        #[arg(long)]
        fail_on_restriction: bool,
        /// Return a nonzero status when the latest run contains partial scans.
        #[arg(long)]
        fail_on_partial: bool,
        /// Exit unsuccessfully on a zero-row scan in the latest run or preview.
        #[arg(long)]
        fail_on_empty: bool,
    },
    /// Match chronological publisher scans to recorded reviews and custody offline.
    DiscoveryInbox {
        /// Initialized vault configuration to inspect.
        #[arg(long)]
        config: PathBuf,
        /// Saved chronological discover-hub snapshot. Repeat up to 64 times.
        #[arg(
            long = "snapshot",
            required_unless_present = "scan_dir",
            conflicts_with = "scan_dir"
        )]
        snapshots: Vec<PathBuf>,
        /// Directory of named chronological author scans from discovery-refresh.
        #[arg(long)]
        scan_dir: Option<PathBuf>,
        /// Include creations and updates since this UTC day (YYYY-MM-DD).
        #[arg(long)]
        since: Option<String>,
        /// Include entries reporting this exact publisher task. Repeat up to 16 times.
        #[arg(long = "pipeline-tag")]
        pipeline_tags: Vec<String>,
        /// Include entries with at least one missing or invalid pipeline tag.
        #[arg(long)]
        untagged: bool,
        /// Exclude exact pins with any catalog review or recorded original.
        #[arg(long)]
        unrecorded: bool,
        /// Only unrecorded pins with consistent commits and public access flags.
        #[arg(long)]
        reviewable: bool,
        /// Limit results to repositories with a review or original at any revision.
        #[arg(long)]
        known_repos: bool,
    },
    /// Compare two complete pinned inventories or saved resolve reports offline.
    CompareInventories {
        /// Earlier inventory or reference variant.
        #[arg(long)]
        previous: PathBuf,
        /// Later inventory or alternative variant.
        #[arg(long)]
        current: PathBuf,
        /// Exact GGUF path in the previous inventory. Repeat up to 64 times. Includes split siblings.
        #[arg(long)]
        select: Vec<String>,
        /// Exit unsuccessfully if selected paths differ or lack matching SHA-256 evidence.
        #[arg(long, requires = "select")]
        fail_on_selected_change: bool,
    },
    /// Check candidate weight and projector identities against saved access reports offline.
    RecoveryEvidence {
        /// Earlier complete inventory or saved resolution report.
        #[arg(long)]
        reference: PathBuf,
        /// Possible replacement inventory or resolution report.
        #[arg(long)]
        candidate: PathBuf,
        /// Live scout report for an exact candidate file. Repeat up to 256 times.
        #[arg(long = "scout")]
        scouts: Vec<PathBuf>,
    },
    /// Compare weight and projector coverage across multiple pinned inventories offline.
    RecoveryCandidates {
        /// Complete inventory or saved resolve report. Repeat up to 64 times.
        #[arg(long = "reference", required = true)]
        references: Vec<PathBuf>,
        /// Possible replacement inventory or resolve report. Repeat up to 64 times.
        #[arg(long = "candidate", required = true)]
        candidates: Vec<PathBuf>,
    },
    /// Locate matching weight or projector hashes across saved inventories offline.
    LocateWeights {
        /// Complete inventory or saved resolve report to look for.
        #[arg(long)]
        reference: PathBuf,
        /// Alternative inventory or saved resolve report. Repeat up to 64 times.
        #[arg(long = "candidate", required = true)]
        candidates: Vec<PathBuf>,
        /// Compare only files with this role on both sides.
        #[arg(long, value_enum, default_value = "weight")]
        role: crate::inventory_diff::locate::Selection,
    },
    /// Read bounded local model-news feeds offline into a deduplicated review inbox.
    NewsCheck {
        /// Path to a local JSON Feed 1.1, RSS 2.0, or Atom file. Repeat as needed.
        #[arg(long = "feed", required = true)]
        feeds: Vec<PathBuf>,
        /// Mark items older than this many days as stale.
        #[arg(long, default_value_t = 30)]
        stale_days: u32,
    },
    /// Compare public access to one pinned weight file. Offline unless --check is given.
    Scout {
        /// Hugging Face owner/model or official model URL.
        #[arg(long)]
        repo: String,
        /// Exact 40-character lowercase commit hash.
        #[arg(long)]
        revision: String,
        /// One .safetensors or .gguf path in that revision.
        #[arg(long)]
        file: String,
        /// Optional local news feed for context only. Repeat for multiple feeds.
        #[arg(long = "feed")]
        feeds: Vec<PathBuf>,
        /// Earlier scout JSON for the same pinned file.
        #[arg(long)]
        previous: Option<PathBuf>,
        /// Make one anonymous metadata request. Never follow the download redirect.
        #[arg(long, conflicts_with = "replay")]
        check: bool,
        /// Recompute a comparison offline from a saved scout JSON report.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Use the publisher proxy setting for --check.
        #[arg(long, requires = "check")]
        config: Option<PathBuf>,
    },
    /// Run a bounded, paginated Hugging Face model discovery query or inspect a saved snapshot offline.
    DiscoverHub {
        /// Read network routing from this vault configuration.
        #[arg(long, conflicts_with = "from_snapshot")]
        config: Option<PathBuf>,
        /// Free-text model search query.
        #[arg(long, conflicts_with = "from_snapshot")]
        search: Option<String>,
        /// Filter by Hugging Face author/organization.
        #[arg(long, conflicts_with = "from_snapshot")]
        author: Option<String>,
        /// Filter by Hugging Face tag (for example safetensors or gguf).
        #[arg(long, conflicts_with = "from_snapshot")]
        filter: Option<String>,
        /// Maximum candidates per page (1 to 100).
        #[arg(long, default_value_t = 20, conflicts_with = "from_snapshot")]
        limit: u32,
        /// Maximum pages to fetch in one run (1 to 5).
        #[arg(long, default_value_t = 2, conflicts_with = "from_snapshot")]
        max_pages: u32,
        /// Fetch newest repositories first by creation or last modification.
        #[arg(long, value_enum, conflicts_with = "from_snapshot")]
        sort: Option<crate::hub_discovery::DiscoverySort>,
        /// Compare against an earlier snapshot with the same chronological query.
        #[arg(long)]
        previous: Option<PathBuf>,
        /// Save this scan to a new file, even when comparing with a previous scan.
        #[arg(long, conflicts_with = "from_snapshot")]
        output: Option<PathBuf>,
        /// Inspect a saved discovery snapshot completely offline.
        #[arg(long)]
        from_snapshot: Option<PathBuf>,
    },
    /// Inspect a public source and persist its exact evidence and destination.
    Propose {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Hugging Face repository id or official hub URL.
        #[arg(long)]
        repo: String,
        /// Branch, tag, or commit to resolve.
        #[arg(long, default_value = "main")]
        revision: String,
        /// File profile for this review. Defaults to the config's [files] profile.
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(["publisher-safetensors-v1", "selected-gguf-v1"]))]
        profile: Option<String>,
        /// Relative GGUF path to keep. Repeat for each file. Requires profile selected-gguf-v1.
        #[arg(long = "select")]
        select: Vec<String>,
    },
    /// Browse saved source reviews offline.
    Proposals {
        /// Path to the vault configuration file.
        #[arg(long, global = true)]
        config: Option<PathBuf>,
        #[command(subcommand)]
        command: ProposalCommand,
    },
    /// Approve or reject a saved review. Approval lets fetch and watch download it.
    Decide {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Exact plan id from proposals list.
        #[arg(long)]
        plan: String,
        /// approve (record a grant so fetch and watch may download) or reject.
        #[arg(long, value_enum)]
        decision: DecisionChoice,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum WatchCommand {
    /// Run one bounded pass over configured watches.
    Watch {
        /// Emit brief start and outcome markers on stderr for the Linux system service.
        #[arg(long)]
        journal_events: bool,
        /// Refuse watch unless the visible Linux data mount has the expected UUID.
        #[arg(long)]
        require_data_uuid: Option<String>,
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Downloads (staging) folder. Defaults to the `downloads-folder` setting.
        #[arg(long)]
        stage: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum ScheduleCommand {
    /// Show or change the timer that runs one watch pass (daily by default).
    Schedule {
        #[command(subcommand)]
        command: ScheduleAction,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum ScheduleAction {
    /// Inspect the prepared Linux system timer and mount without opening a vault.
    SystemHealth {
        /// Expected filesystem UUID from the independent installation record.
        #[arg(long)]
        data_uuid: String,
    },
    /// Show the timer, command, and digest. Changes nothing.
    Preview {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Downloads (staging) folder. Defaults to the `downloads-folder` setting.
        #[arg(long)]
        stage: Option<PathBuf>,
    },
    /// Write that timer after the preview digest matches.
    Install {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Downloads (staging) folder. Defaults to the `downloads-folder` setting.
        #[arg(long)]
        stage: Option<PathBuf>,
        /// Digest printed by schedule preview.
        #[arg(long)]
        preview: String,
    },
    /// Remove only the ModelPrepper timer.
    Remove,
    /// Inspect host scheduler state and compare installed timer files against config.
    Status {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Downloads (staging) folder. Defaults to the `downloads-folder` setting.
        #[arg(long)]
        stage: Option<PathBuf>,
    },
    /// Pause the installed timer without deleting its unit files.
    Pause,
    /// Resume a previously installed timer using its existing unit files.
    Resume,
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum LocalCopiesCommand {
    /// Hash a local folder against a resolved commit. Reads only; nothing is copied.
    VerifyLocal {
        /// Vault configuration. Required with --plan so no network access is needed.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Saved plan id to verify against, without contacting the publisher.
        #[arg(long, conflicts_with = "repo")]
        plan: Option<String>,
        /// Hugging Face repository id or official hub URL to resolve.
        #[arg(long)]
        repo: Option<String>,
        /// Branch, tag, or commit to resolve.
        #[arg(long, default_value = "main")]
        revision: String,
        /// Local model directory. Symlinks are not followed.
        #[arg(long)]
        path: PathBuf,
    },
    /// Read offline checklists for running, using or modifying local models.
    ToolGuide {
        /// Omit for eight task guides. Choose run, agent, coding, documents, transcribe, vision, modify or recover. Use security-research for an optional data-only record.
        topic: Option<String>,
    },
    /// Preview a verified tool set. Confirm to restore it to a new folder.
    RestoreTools {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Exact saved local tool plan from keep-tools or status.
        #[arg(long)]
        plan: String,
        /// Existing absolute folder outside the vault where a new folder will be created.
        #[arg(long)]
        parent: PathBuf,
        /// Repeat the preview with its digest to copy the reviewed files.
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Preview a local folder of runtime archives and tools. Confirm to keep its bytes.
    KeepTools {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Dedicated local folder containing only the files you intend to keep.
        #[arg(long)]
        path: PathBuf,
        /// Short name for this set of tools, for example text-runtime-linux.
        #[arg(long)]
        name: String,
        /// Copy the exact set shown in a previous preview using its digest.
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Link a preserved model plan to a kept tool set, or remove a link.
    LinkTools {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Exact preserved model plan id from status.
        #[arg(long)]
        plan: String,
        /// Exact kept tool set plan id from keep-tools or status.
        #[arg(long)]
        tools: String,
        /// Short optional note describing how this tool set pairs with the model.
        #[arg(long, conflicts_with = "remove")]
        note: Option<String>,
        /// Remove the link between this model plan and tool set.
        #[arg(long)]
        remove: bool,
    },
    /// List links and unlinked plans. Optionally verify linked files on disk.
    ToolLinks {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Optional model or tool plan id to filter links and unlinked entries.
        #[arg(long)]
        plan: Option<String>,
        /// Hash each linked model and tool set on disk. Does not execute files.
        #[arg(long)]
        verify: bool,
    },
    /// Explicitly protect one preserved revision, or remove its protection pin.
    Protect {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Exact preserved plan id from status.
        #[arg(long)]
        plan: String,
        /// Optional short reason for protecting this revision.
        #[arg(long, conflicts_with = "remove")]
        reason: Option<String>,
        /// Remove the explicit protection pin without deleting custody or files.
        #[arg(long)]
        remove: bool,
    },
    /// List explicitly protected revisions offline.
    Protected {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
    /// Preview retention pools and protected-stash usage offline in dry-run mode (never deletes files).
    RetentionPreview {
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Retention policy mode override: `keep-all` or `make-room`; defaults to config [retention].mode.
        #[arg(long)]
        mode: Option<String>,
        /// Newest sealed revisions to keep per repository under `make-room` (minimum 1); defaults to config [retention].keep_revisions.
        #[arg(long)]
        keep_revisions: Option<usize>,
        /// Protected stash cap override (for example 500GB); defaults to config [retention].stash_cap_bytes or half of max_stored_bytes.
        #[arg(long)]
        stash_cap: Option<String>,
    },
    /// Qualify a bounded local recovery manifest against a saved publisher review offline.
    VerifyLocator {
        /// Vault configuration file (required only when --plan is provided).
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Optional saved review plan id to compare against the recovery manifest or index.
        #[arg(long)]
        plan: Option<String>,
        /// Path to a local schema-1 recovery locator JSON manifest.
        #[arg(long, conflicts_with = "index")]
        manifest: Option<PathBuf>,
        /// Path to a local schema-1 multi-locator recovery index JSON file (detects shared upstream origins).
        #[arg(long, conflicts_with = "manifest")]
        index: Option<PathBuf>,
    },
    /// Print read-only runner hand-off commands for a sealed copy without moving or modifying the vault.
    Runner {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to hand off.
        #[arg(long)]
        plan: String,
        /// Target runner: llama-cpp, ollama, lm-studio, jan, or vllm.
        #[arg(long)]
        target: String,
    },
    /// Inspect GGUF structure in a saved bundle offline, without running it.
    InspectGguf {
        /// Directory containing modelprepper-bundle.json.
        #[arg(long)]
        bundle: PathBuf,
        /// Lowercase SHA-256 of a separately reviewed chat template.
        #[arg(long)]
        template_sha256: Option<String>,
    },
    /// Inspect Safetensors headers and chat templates in a saved bundle offline.
    InspectSafetensors {
        /// Directory containing modelprepper-bundle.json.
        #[arg(long)]
        bundle: PathBuf,
    },
    /// Verify oldest or unverified custody and replica bundles offline within an optional byte budget.
    Scrub {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Budget attempted payloads, including failed checks (e.g. 20GB). Defer large copies that do not fit.
        #[arg(long)]
        max_bytes: Option<String>,
        /// Check previously unverified and oldest-verified copies first.
        #[arg(long, num_args = 0..=1, default_missing_value = "true", default_value_t = true)]
        oldest_first: bool,
    },
    /// Repair a damaged custody copy from a verified replica, or heal a replica from custody.
    Repair {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to repair.
        #[arg(long)]
        plan: String,
        /// Verified donor replica volume label (heals primary custody).
        #[arg(long, conflicts_with = "to_replica")]
        from_replica: Option<String>,
        /// Damaged target replica volume label (heals replica from primary custody).
        #[arg(long, conflicts_with = "from_replica")]
        to_replica: Option<String>,
    },
    /// Manage offline Reed-Solomon parity sidecars for single-drive recovery.
    Parity {
        #[command(subcommand)]
        action: ParityAction,
    },
    /// Owner Ed25519, ML-DSA-65, or hybrid signing, verification, and OMS inspection.
    Sign {
        #[command(subcommand)]
        action: SignAction,
    },
    /// Export a read-only runtime view outside managed vault volumes.
    ViewExport {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to project as a read-only runtime view.
        #[arg(long)]
        plan: String,
        /// New absolute directory path outside the catalog, staging, and vault volumes.
        #[arg(long)]
        output: PathBuf,
    },
    /// Preview or inspect a pinned GitHub Releases runtime tag without downloading assets.
    RuntimeRelease {
        #[command(subcommand)]
        action: RuntimeReleaseAction,
    },
    /// Export one verified sealed bundle as an RFC 8493 BagIt v1.0 directory.
    ExportBagit {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to export.
        #[arg(long)]
        plan: String,
        /// New absolute directory path outside the catalog and vault volumes.
        #[arg(long)]
        output: PathBuf,
    },
    /// Verify an RFC 8493 BagIt v1.0 directory offline without mutating the vault.
    VerifyBagit {
        /// Absolute path to the BagIt directory to verify.
        #[arg(long)]
        bag: PathBuf,
    },
    /// Verify an RFC 8493 BagIt v1.0 directory offline and import it as local-baseline.
    ImportBagit {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Absolute path to the BagIt directory to verify and import.
        #[arg(long)]
        bag: PathBuf,
        /// Destination volume label. Defaults to the configured default volume.
        #[arg(long)]
        volume: Option<String>,
    },
    /// Compare two saved status snapshots offline.
    VaultDiff {
        /// Path to the first saved status snapshot file.
        #[arg(long)]
        left: PathBuf,
        /// Path to the second saved status snapshot file.
        #[arg(long)]
        right: PathBuf,
    },
    /// Hash one preserved plan on its custody volume or a named replica.
    VerifySealed {
        /// Compare verified payload with a target disk allowance such as 20GB.
        #[arg(long)]
        target_free: Option<String>,
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id. Other plans are not hashed.
        #[arg(long)]
        plan: String,
        /// Check the recorded copy on this volume. Defaults to the custody volume.
        #[arg(long)]
        volume: Option<String>,
    },
    /// Copy or move a verified local folder into the vault.
    Adopt {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Pending plan id whose resolved evidence must match the folder.
        #[arg(long)]
        plan: String,
        /// Local model directory produced outside ModelPrepper.
        #[arg(long)]
        path: PathBuf,
        /// Remove source files only after the destination is re-verified and recorded.
        #[arg(long = "move", conflicts_with = "copy")]
        move_source: bool,
        /// Copy into the vault and leave the source in place. This is the default.
        #[arg(long)]
        copy: bool,
        /// Reuse identical verified custody files on the same volume via copy_file_range.
        #[arg(long)]
        dedup: bool,
    },
    /// Download, verify and seal an approved revision.
    Fetch {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Pending plan id that has a current grant.
        #[arg(long)]
        plan: String,
        /// Downloads (staging) folder. Defaults to the `downloads-folder` setting.
        #[arg(long)]
        stage: Option<PathBuf>,
    },
    /// Copy a sealed revision or verified local adoption to another volume offline.
    Replica {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id of the revision to replicate.
        #[arg(long)]
        plan: String,
        /// Destination volume label. It must differ from the sealing volume.
        #[arg(long)]
        volume: String,
    },
    /// Rebuild custody from on-volume bundles. No network and no approvals.
    Rebuild {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
    /// Record a local folder that has no upstream proof.
    Import {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Local directory outside the catalog and volumes.
        #[arg(long)]
        path: PathBuf,
        /// Operator repository label. It is not resolved.
        #[arg(long)]
        repo: String,
        /// 40-hex label. It is not an upstream pin.
        #[arg(long)]
        revision: String,
        /// Destination volume label.
        #[arg(long)]
        volume: String,
    },
    /// Read-only inventory of local runtime stores.
    Local {
        #[command(subcommand)]
        command: LocalCommand,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum ParityAction {
    /// Generate a Reed-Solomon parity sidecar for one verified custody copy.
    Create {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to protect with parity shards.
        #[arg(long)]
        plan: String,
        /// Parity redundancy percentage (5 to 50).
        #[arg(long, default_value_t = 10)]
        redundancy_percent: u8,
    },
    /// Verify a custody copy against its parity sidecar offline.
    Verify {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to verify.
        #[arg(long)]
        plan: String,
    },
    /// Reconstruct damaged payload shards from the parity sidecar and verify hashes.
    Repair {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to repair.
        #[arg(long)]
        plan: String,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum SignAction {
    /// Generate a fresh private owner signing key file (ed25519, ml-dsa-65, or hybrid-ed25519-ml-dsa-65).
    Keygen {
        /// New absolute path for the private key file.
        #[arg(long)]
        output: PathBuf,
        /// Key algorithm: ed25519 (default), ml-dsa-65, or hybrid-ed25519-ml-dsa-65.
        #[arg(long, default_value = "ed25519")]
        algorithm: String,
    },
    /// Sign or renew one verified custody bundle manifest with an owner key.
    Bundle {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Custody plan id to sign.
        #[arg(long)]
        plan: String,
        /// Absolute path to the private owner key file.
        #[arg(long)]
        key: PathBuf,
        /// Preserve the existing verified signature in historical_signatures while issuing a v3 renewal.
        #[arg(long)]
        renew: bool,
    },
    /// Verify an owner signature over a bundle manifest offline.
    Verify {
        /// Directory holding `modelprepper-bundle.json` and its signature sidecar.
        #[arg(long)]
        bundle: PathBuf,
        /// Optional expected lowercase 64-hex key_id or Ed25519 public key hex.
        #[arg(long)]
        public_key: Option<String>,
        /// Verification policy: allow-legacy (default), pq-required, or hybrid-required.
        #[arg(long, default_value = "allow-legacy")]
        policy: String,
        /// Optional absolute path to a trust anchor JSON file.
        #[arg(long)]
        trust_anchor: Option<PathBuf>,
    },
    /// Sign or renew a readiness recipe's version 2 recorded drill observation offline.
    Drill {
        /// Input readiness recipe JSON file.
        #[arg(long)]
        recipe: PathBuf,
        /// Absolute path to the private owner key file.
        #[arg(long)]
        key: PathBuf,
        /// New absolute output path for the signed recipe JSON file.
        #[arg(long)]
        output: PathBuf,
    },
    /// Structurally inspect an OpenSSF Model Signing or Sigstore JSON envelope offline.
    InspectOms {
        /// Absolute path to the OMS or Sigstore JSON envelope file.
        #[arg(long)]
        envelope: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum RuntimeReleaseAction {
    /// Preview the exact GitHub Releases API URL offline.
    Preview {
        /// GitHub repository in owner/name form.
        #[arg(long)]
        repo: String,
        /// Exact pinned release tag.
        #[arg(long)]
        tag: String,
    },
    /// Inspect release assets from a saved JSON snapshot or one live tag query.
    Inspect {
        /// Vault configuration file used for proxy routing on live queries.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Optional saved GitHub Releases JSON snapshot path for offline inspection.
        #[arg(long)]
        snapshot: Option<PathBuf>,
        /// GitHub repository in owner/name form.
        #[arg(long)]
        repo: Option<String>,
        /// Exact pinned release tag.
        #[arg(long)]
        tag: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum PreviewCommand {
    /// Preview an untrusted local inventory. Never authorizes model transfers.
    Plan {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Local inventory JSON to preview. It cannot authorize a transfer.
        #[arg(long)]
        inventory: PathBuf,
        /// Observed free bytes, excluding unknown transfer workspace.
        #[arg(long)]
        available_bytes: u64,
        /// Relative GGUF path (root or subfolder) to keep. Repeat for each file. Requires profile selected-gguf-v1.
        #[arg(long = "select")]
        select: Vec<String>,
    },
    /// Compare pinned candidate sizes with the storage ceiling. Nothing is reserved.
    Budget {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Budget request JSON. See examples/budget.json. Unknown schemas are reported.
        #[arg(long)]
        request: PathBuf,
    },
    /// Report a data-only kit. Slots stay empty until a person names a pick.
    Kit {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Kit TOML. Unknown schema versions are reported and not rewritten.
        #[arg(long)]
        kit: PathBuf,
    },
    /// Preview, store, list, remove, export, diff, or select a shared list, and report matching custody. Nothing is downloaded.
    Collection {
        #[command(subcommand)]
        command: CollectionAction,
    },
    /// Search the reviewed source catalog. Nothing is downloaded or approved.
    Discover {
        /// Constraint TOML. See examples/discovery.toml.
        #[arg(long)]
        file: PathBuf,
        /// Return matches after this source id.
        #[arg(long)]
        after: Option<String>,
        /// Page size from 1 to 100.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Compare local recipes and simulate losing each named storage domain offline.
    Survival(crate::survival::Inputs),
    /// Read a local recipe and report offline readiness.
    Readiness {
        /// Versioned runtime recipe JSON. See examples/recipe.json.
        #[arg(long)]
        recipe: PathBuf,
        /// Hash all retained model and runtime files, including those larger than 2 MiB.
        #[arg(long)]
        full_hash: bool,
        /// Verify this retained log against the digest in a version 2 prior drill.
        #[arg(long)]
        evidence_log: Option<PathBuf>,
        /// Require the recorded drill signature to match this 64-hex key_id or Ed25519 public key.
        #[arg(long)]
        public_key: Option<String>,
        /// Drill signature policy: allow-legacy (default), pq-required, or hybrid-required.
        #[arg(long, default_value = "allow-legacy")]
        signature_policy: String,
        /// Optional absolute path to a trust anchor JSON file.
        #[arg(long)]
        trust_anchor: Option<PathBuf>,
        /// Directory containing the recipe's retained runtime artifact. Defaults to the model directory.
        #[arg(long)]
        runtime_root: Option<PathBuf>,
        /// Directory of retained model files. A missing directory is reported and not created.
        #[arg(long)]
        path: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum CollectionAction {
    /// List the entries in a collection file. The file is not rewritten.
    Preview {
        /// Collection TOML. See examples/collection.toml.
        #[arg(long)]
        file: PathBuf,
    },
    /// Write the parsed list into the catalog. Archived revisions stay put.
    Store {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection TOML. See examples/collection.toml.
        #[arg(long)]
        file: PathBuf,
    },
    /// Page stored collection names. Name order is not a rank.
    List {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Return collections after this name.
        #[arg(long)]
        after: Option<String>,
        /// Page size from 1 to 100.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Read one stored list. The catalog is not rewritten.
    Show {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection name from the file.
        #[arg(long)]
        name: String,
    },
    /// Delete one stored list. Archived revisions stay.
    Remove {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection name to delete from the catalog.
        #[arg(long)]
        name: String,
    },
    /// Compare one schema 1 file with the stored list. Neither side is changed.
    Diff {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection TOML. Comments are ignored. An unknown schema is not compared.
        #[arg(long)]
        file: PathBuf,
    },
    /// Write one stored list to a new schema 1 file. The catalog is not changed.
    Export {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection name from the catalog.
        #[arg(long)]
        name: String,
        /// New schema 1 file. An existing path is left unchanged.
        #[arg(long)]
        output: PathBuf,
    },
    /// Keep stored entries that match exact text. Stored order is not a rank.
    Select {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection name from the catalog.
        #[arg(long)]
        name: String,
        /// Constraint TOML. evaluation_value is exact text, not a score.
        #[arg(long)]
        file: PathBuf,
    },
    /// Report custody rows that match one stored list. Nothing is hashed.
    Custody {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
        /// Collection name from the catalog.
        #[arg(long)]
        name: String,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum ProposalCommand {
    /// Page saved source reviews in ascending plan id order.
    List {
        /// Return reviews after this plan id.
        #[arg(long)]
        after: Option<String>,
        /// Page size from 1 to 100.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Inspect one saved source review by exact plan id.
    Show {
        /// Exact plan id from proposals list.
        #[arg(long)]
        plan: String,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum LocalCommand {
    /// List Ollama tags from manifests only. Never calls the daemon or changes blobs.
    List {
        /// Ollama models directory. Defaults to the usual store locations.
        #[arg(long)]
        ollama_dir: Option<PathBuf>,
        /// Vault configuration used only to compare preserved content digests.
        #[arg(long)]
        config: Option<PathBuf>,
        /// text or json. Omit to follow the terminal: text on a terminal, JSON in a pipe.
        #[arg(long, value_enum)]
        format: Option<OutputFormat>,
    },
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum SettingsAction {
    /// Change one setting: quota, keep-free, weekly-cap, downloads-folder or
    /// check-frequency, download-window (UTC HH:MM-HH:MM or always). Sizes read like 400GB, 1.5TB or 20 GB; weekly-cap also
    /// takes unlimited; check-frequency takes hourly, 6h, daily or weekly.
    Set {
        /// Setting name.
        name: String,
        /// New value.
        value: String,
    },
    /// Apply a named non-policy preset (currently `prepared`).
    Preset {
        /// Preset name (`prepared`).
        name: String,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum OutputFormat {
    Json,
    Text,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum DecisionChoice {
    Approve,
    Reject,
}

// Standalone commands work before setup. A named config must exist, and
// unreadable defaults must not silently turn a proxy into a direct route.
fn network_proxy(path: Option<PathBuf>) -> Result<Option<String>> {
    let required = path.is_some()
        || std::env::var_os(crate::settings::CONFIG_ENV).is_some_and(|v| !v.is_empty());
    let path = path.unwrap_or_else(crate::settings::default_config_path);
    if !required
        && (!path.is_absolute()
            || std::fs::symlink_metadata(&path)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
    {
        return Ok(None);
    }
    Ok(Config::parse(&read_text(&path)?)?.network.map(|n| n.proxy))
}

fn located_config(path: &Path) -> Result<Config> {
    crate::vault::locate(&Config::parse(&read_text(path)?)?, path)
}

fn report_config(path: &Path, inspect_only: bool) -> Result<Config> {
    let mut config = located_config(path)?;
    config.inspect_only = inspect_only;
    Ok(config)
}

#[derive(Debug, Subcommand)]
#[command(term_width = 80)]
pub enum ConfigCommand {
    /// Create a config file. Does not create the vault.
    Init {
        /// Config file to create. Defaults to the standard location; refuses to overwrite.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        output: PathBuf,
        /// Catalog directory. Must not overlap the volume.
        #[arg(long)]
        catalog: PathBuf,
        /// Storage directory. Must not overlap the catalog.
        #[arg(long)]
        volume: PathBuf,
    },
    /// Check a config file without contacting a publisher.
    Check {
        /// Vault configuration file. Defaults to the standard location; see `settings`.
        #[arg(long, default_value_os_t = crate::settings::default_config_path(), hide_default_value = true)]
        config: PathBuf,
    },
}

pub fn execute(cli: Cli) -> Result<CommandOutput> {
    execute_in(cli, View::piped())
}

pub fn execute_in(cli: Cli, view: View) -> Result<CommandOutput> {
    execute_with(cli, view, &mut crate::schedule::SystemRunner, None)
}

pub(crate) fn execute_with(
    cli: Cli,
    view: View,
    runner: &mut dyn crate::schedule::HostRunner,
    unit_dir: Option<&Path>,
) -> Result<CommandOutput> {
    let quiet = cli.quiet;
    let _notices = crate::network::Notices::begin(view.stderr_terminal && !view.json && !quiet);
    match cli.command {
        Command::Setup(cmd) => execute_setup(cmd, quiet, view),
        Command::Review(cmd) => execute_review(cmd, quiet, view),
        Command::LocalCopies(cmd) => execute_local_copies(cmd, quiet, view),
        Command::Preview(cmd) => execute_preview(cmd, quiet, view),
        Command::Watches(cmd) => execute_watches(cmd, quiet, view, runner),
        Command::Schedule(cmd) => execute_schedule(cmd, view, runner, unit_dir),
    }
}

// Only echo paths explicitly supplied to this CLI invocation. Never expose
// inferred home paths or add private command arguments to the MCP reports.
fn scope_review(command: &mut String, repo: &str, path: &Path) -> Result<Vec<String>> {
    let path = path
        .to_str()
        .filter(|s| !s.is_empty() && crate::present::sanitize_terminal(s) == *s)
        .ok_or_else(|| {
            Error::new(
                "unsafe_path",
                "Use a printable UTF-8 configuration path for review suggestions.",
            )
        })?;
    // A value originally passed as --config=-name must still be parsed as
    // a filename when handed off as two separate arguments.
    let relative;
    let path = if path.starts_with('-') {
        relative = format!("./{path}");
        &relative
    } else {
        path
    };
    let args = ["add", repo, "--review", "--config", path]
        .into_iter()
        .map(str::to_owned)
        .collect();
    #[cfg(not(windows))]
    let quoted = crate::runner::posix_quote(path);
    #[cfg(windows)]
    let quoted = {
        // PowerShell treats typographic quotes as delimiters too.
        if path.contains([
            '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}', '\u{201c}', '\u{201d}', '\u{201e}',
            '\u{201f}',
        ]) {
            return Err(Error::new(
                "unsafe_path",
                "Use a configuration path without typographic quotes for PowerShell review suggestions.",
            ));
        }
        format!("'{}'", path.replace('\'', "''"))
    };
    command.push_str(" --config ");
    command.push_str(&quoted);
    Ok(args)
}

#[test]
fn scoped_review_quotes_only_the_display_and_keeps_argument_boundaries() {
    let mut command = String::from("modelprepper add org/model --review");
    let input = "two words/it's $vault.toml";
    let args = scope_review(&mut command, "org/model", Path::new(input)).unwrap();
    assert_eq!(args, ["add", "org/model", "--review", "--config", input]);
    #[cfg(not(windows))]
    assert!(command.ends_with(r"--config 'two words/it'\''s $vault.toml'"));
    #[cfg(windows)]
    assert!(command.ends_with("--config 'two words/it''s $vault.toml'"));
    assert_eq!(
        scope_review(&mut String::new(), "org/model", Path::new("-x")).unwrap()[4],
        "./-x"
    );
    for bad in ["a\nb", "a\u{202e}b"] {
        assert!(scope_review(&mut String::new(), "org/model", Path::new(bad)).is_err());
    }
}

#[inline(never)]
fn execute_review(cmd: ReviewCommand, _quiet: bool, view: View) -> Result<CommandOutput> {
    match cmd {
        ReviewCommand::Keep {
            config,
            source,
            revision,
            select,
            preferences,
            scan_to,
            from_inbox,
            apply,
        } => {
            use crate::vault::keep;
            let rules = match preferences {
                Some(path) => keep::Preferences::parse(&read_text(&path)?)?,
                None => keep::Preferences::one(source.unwrap_or_default(), revision, select),
            };
            let cfg = report_config(&config, !apply || scan_to.is_some())?;
            let result = if let Some(dir) = scan_to {
                keep::with_inbox(&cfg, rules, apply, &dir, true)?
            } else if let Some(dir) = from_inbox {
                keep::with_inbox(&cfg, rules, apply, &dir, false)?
            } else {
                keep::run(&cfg, rules, apply)?
            };
            show(&view, &result, result.ok, keep::Report::render)
        }
        ReviewCommand::Lineup {
            config,
            memory,
            budget,
            archive,
            include_community,
        } => {
            let mut cfg = Config::parse(&read_text(&config)?)?;
            cfg.inspect_only = true;
            let size = |s: String| crate::settings::parse_size(&s, false);
            let report = crate::vault::lineup::preview(
                &crate::vault::locate(&cfg, &config)?,
                memory.map(size).transpose()?,
                budget.map(size).transpose()?,
                archive,
                include_community,
            )?;
            show(&view, &report, true, |r| r.render())
        }
        ReviewCommand::Add {
            source,
            config,
            revision,
            select,
            review,
            inspect_only,
            starter,
            packs,
        } => {
            let selected = config
                .clone()
                .unwrap_or_else(crate::settings::default_config_path);
            if starter || packs {
                let located = if selected.exists() {
                    Some(located_config(&selected)?)
                } else {
                    None
                };
                if packs {
                    let mut report = crate::fit::capability_packs(located.as_ref())?;
                    if let Some(path) = &config {
                        for pack in &mut report.packs {
                            pack.review_args = Some(
                                pack.review_commands
                                    .iter_mut()
                                    .zip(&pack.models)
                                    .map(|(command, repo)| scope_review(command, repo, path))
                                    .collect::<Result<_>>()?,
                            );
                        }
                    }
                    return show(&view, &report, true, |report| {
                        crate::present::render_capability_packs(report, view.columns)
                    });
                }
                let mut report = crate::fit::starter_report(located.as_ref())?;
                if let Some(path) = &config {
                    for entry in &mut report.entries {
                        entry.review_args = Some(scope_review(
                            &mut entry.review_command,
                            entry.repo_id,
                            path,
                        )?);
                    }
                }
                return show(&view, &report, true, |report| {
                    crate::present::render_starter(report, view.color, view.columns)
                });
            }
            let source = source.ok_or_else(|| {
                Error::new(
                    "invalid_repo",
                    "pass a Hugging Face owner/model or --starter",
                )
            })?;
            let config = report_config(&selected, inspect_only)?;
            let choice = crate::config::FileChoice {
                profile: (!select.is_empty())
                    .then(|| crate::config::SELECTED_GGUF_PROFILE.to_owned()),
                select,
            };
            if review {
                let proposal = crate::vault::propose(&config, &source, &revision, &choice)?;
                show(&view, &proposal, true, |proposal| {
                    crate::present::render_proposal(proposal, view.color, view.columns)
                })
            } else {
                let preview = crate::vault::preview_add(&config, &source, &revision, &choice)?;
                show(&view, &preview, true, |preview| {
                    crate::present::render_add(preview, view.color, view.columns)
                })
            }
        }
        ReviewCommand::Propose {
            config,
            repo,
            revision,
            profile,
            select,
        } => {
            let proposal = crate::vault::propose(
                &located_config(&config)?,
                &repo,
                &revision,
                &crate::config::FileChoice { profile, select },
            )?;
            show(&view, &proposal, true, |proposal| {
                crate::present::render_proposal(proposal, view.color, view.columns)
            })
        }
        ReviewCommand::Proposals { config, command } => {
            let config_path = config.unwrap_or_else(crate::settings::default_config_path);
            let config = located_config(&config_path)?;
            match command {
                ProposalCommand::List { after, limit } => {
                    let page = crate::vault::proposals(&config, after.as_deref(), limit)?;
                    show(&view, &page, true, |page| {
                        crate::present::render_proposals(page, view.color, view.columns)
                    })
                }
                ProposalCommand::Show { plan } => {
                    let proposal = crate::vault::show_proposal(&config, &plan)?;
                    show(&view, &proposal, true, |proposal| {
                        crate::present::render_proposal(proposal, view.color, view.columns)
                    })
                }
            }
        }
        ReviewCommand::Decide {
            config,
            plan,
            decision,
        } => {
            let decision = match decision {
                DecisionChoice::Approve => crate::vault::Decision::Approved,
                DecisionChoice::Reject => crate::vault::Decision::Rejected,
            };
            let proposal = crate::vault::decide(&located_config(&config)?, &plan, decision)?;
            show(&view, &proposal, true, |proposal| {
                crate::present::render_proposal(proposal, view.color, view.columns)
            })
        }
        ReviewCommand::DiscoveryRefresh {
            baseline,
            output,
            check,
            config,
            monitor,
            fail_on_change,
            fail_on_restriction,
            fail_on_partial,
            fail_on_empty,
        } => {
            use crate::hub_discovery::refresh;
            let plan = refresh::prepare(&baseline, output.as_deref())?.with_monitor(monitor)?;
            let report = if check {
                let output = output.ok_or_else(|| {
                    Error::new("invalid_usage", "refresh requires a new output directory")
                })?;
                plan.run(&output, network_proxy(config)?.as_deref())?
            } else {
                plan.preview()
            };
            let ok = report.ok
                && !(fail_on_change && report.monitor_event_count.is_some_and(|n| n > 0)
                    || fail_on_restriction
                        && report.monitor_restriction_count.is_some_and(|n| n > 0)
                    || fail_on_empty && !report.empty_files.is_empty()
                    || fail_on_partial && report.partial_scans > 0);
            show(&view, &report, ok, refresh::render)
        }
        ReviewCommand::DiscoveryHistory { directories } => {
            use crate::hub_discovery::history;
            let report = history::build(&directories)?;
            show(&view, &report, true, history::render)
        }
        ReviewCommand::DiscoveryMonitor {
            directories,
            config,
            fail_on_recorded_change,
            fail_on_restriction,
            fail_on_change,
            fail_on_partial,
            fail_on_empty,
        } => {
            use crate::hub_discovery::history::monitor;
            let mut report = monitor::build(&directories)?;
            if let Some(path) = config {
                report.match_catalog(&report_config(&path, true)?)?;
            }
            let ok = !(fail_on_change && report.event_count > 0
                || fail_on_recorded_change && report.recorded_event_count.is_some_and(|n| n > 0)
                || fail_on_restriction && report.restriction_count > 0
                || fail_on_empty && !report.latest_empty_files.is_empty()
                || fail_on_partial && report.latest_partial_scans > 0);
            show(&view, &report, ok, monitor::render)
        }
        ReviewCommand::DiscoveryInbox {
            config,
            snapshots,
            scan_dir,
            since,
            pipeline_tags,
            untagged,
            unrecorded,
            reviewable,
            known_repos,
        } => {
            let mut cfg = Config::parse(&read_text(&config)?)?;
            cfg.inspect_only = true;
            let report = crate::hub_discovery::inbox::build(
                &crate::vault::locate(&cfg, &config)?,
                &snapshots,
                scan_dir.as_deref(),
                since,
                crate::hub_discovery::inbox::Filters {
                    pipeline_tags,
                    untagged,
                    unrecorded,
                    reviewable,
                    known_repos,
                },
            )?;
            show(&view, &report, true, crate::hub_discovery::inbox::render)
        }
        ReviewCommand::CompareInventories {
            previous,
            current,
            select,
            fail_on_selected_change,
        } => {
            let report = crate::inventory_diff::compare(&previous, &current, &select)?;
            show(
                &view,
                &report,
                !fail_on_selected_change || report.selection_matches(),
                crate::inventory_diff::render,
            )
        }
        ReviewCommand::RecoveryEvidence {
            reference,
            candidate,
            scouts,
        } => {
            use crate::inventory_diff::evidence;
            let report = evidence::build(&reference, &candidate, &scouts)?;
            show(&view, &report, true, evidence::render)
        }
        ReviewCommand::RecoveryCandidates {
            references,
            candidates,
        } => {
            use crate::inventory_diff::recovery;
            let report = recovery::build(&references, &candidates)?;
            show(&view, &report, true, recovery::render)
        }
        ReviewCommand::LocateWeights {
            reference,
            candidates,
            role,
        } => {
            let report = crate::inventory_diff::locate::find(&reference, &candidates, role)?;
            show(&view, &report, true, crate::inventory_diff::locate::render)
        }
        ReviewCommand::Resolve {
            config,
            repo,
            revision,
        } => {
            let resolved =
                crate::hub::resolve_routed(&repo, &revision, network_proxy(config)?.as_deref())?;
            show(&view, &resolved, true, |resolved| {
                crate::present::render_resolution(resolved, view.color, view.columns)
            })
        }
        ReviewCommand::NewsCheck { feeds, stale_days } => {
            let report = crate::news::read_feed_files(&feeds, stale_days)?;
            let ok = report.unavailable_feed_count == 0;
            show(&view, &report, ok, crate::present::render_news_inbox)
        }
        ReviewCommand::Scout {
            repo,
            revision,
            file,
            feeds,
            previous,
            check,
            replay,
            config,
        } => {
            let target = crate::scout::Target::new(&repo, revision, file)?;
            let http = if check {
                Some(crate::http::Http::routed(
                    network_proxy(config)?.as_deref(),
                )?)
            } else {
                None
            };
            let report = target.run(
                &feeds,
                previous.as_deref(),
                replay.as_deref(),
                http.as_ref(),
            )?;
            show(
                &view,
                &report,
                report.complete(),
                crate::scout::Report::render,
            )
        }
        ReviewCommand::DiscoverHub {
            config,
            search,
            author,
            filter,
            limit,
            max_pages,
            sort,
            previous,
            output,
            from_snapshot,
        } => {
            use crate::hub_discovery::{
                compare_snapshots, discover_sorted, load_snapshot, save_snapshot,
            };
            let previous = previous.as_deref().map(load_snapshot).transpose()?;
            let report = if let Some(path) = from_snapshot {
                load_snapshot(&path)?
            } else {
                let query = crate::hub_discovery::DiscoveryQuery {
                    search,
                    author,
                    filter,
                    limit,
                    max_pages,
                };
                query.validate()?;
                if let Some(prior) = &previous {
                    prior.check_scope(&query, sort, "huggingface.co")?;
                }
                discover_sorted(&query, network_proxy(config)?.as_deref(), sort)?
            };
            let comparison = previous
                .as_ref()
                .map(|prior| compare_snapshots(prior, &report))
                .transpose()?;
            if let Some(path) = output {
                save_snapshot(&path, &report)?;
            }
            if let Some(changes) = comparison {
                show(
                    &view,
                    &changes,
                    true,
                    crate::present::render_discovery_comparison,
                )
            } else {
                show(&view, &report, true, crate::present::render_hub_discovery)
            }
        }
    }
}

#[inline(never)]
fn execute_setup(cmd: SetupCommand, _quiet: bool, view: View) -> Result<CommandOutput> {
    match cmd {
        SetupCommand::Setup {
            config,
            root,
            budget,
            reserve,
            yes,
        } => {
            let report = crate::vault::setup(
                &config,
                root.as_deref(),
                budget.as_deref(),
                reserve.as_deref(),
                yes,
            )?;
            show(&view, &report, true, |report| {
                crate::present::render_setup(
                    report,
                    view.color,
                    view.columns,
                    root.is_none()
                        && reserve.is_none()
                        && config == crate::settings::default_config_path(),
                )
            })
        }
        SetupCommand::Init { config } => {
            let loaded = Config::parse(&read_text(&config)?)?;
            let located = crate::vault::locate(&loaded, &config)?;
            let status = crate::vault::initialize(&located)?;
            show(&view, &status, true, |status| {
                crate::present::render_status(status, view.color, view.columns)
            })
        }
        SetupCommand::AddVolume {
            config,
            label,
            path,
            confirm,
        } => {
            let report = crate::vault::register_volume(&config, &label, &path, confirm.as_deref())?;
            show(&view, &report, true, |r| {
                crate::present::render_registration(r, view.color, view.columns)
            })
        }
        SetupCommand::CatalogBackup {
            config,
            output,
            encrypt,
            passphrase_file,
            passphrase_env,
        } => {
            let passphrase = if encrypt || passphrase_file.is_some() || passphrase_env.is_some() {
                Some(crate::vault::read_passphrase(
                    passphrase_file.as_deref(),
                    passphrase_env.as_deref(),
                )?)
            } else {
                None
            };
            let snapshot = crate::vault::backup_catalog_with_options(
                &located_config(&config)?,
                &output,
                None,
                passphrase.as_deref().map(Vec::as_slice),
            )?;
            show(&view, &snapshot, true, |snapshot| {
                crate::present::render_catalog_backup(snapshot, view.color, view.columns)
            })
        }
        SetupCommand::CatalogRestore {
            config,
            snapshot,
            sha256,
            passphrase_file,
            passphrase_env,
        } => {
            let passphrase = if passphrase_file.is_some() || passphrase_env.is_some() {
                Some(crate::vault::read_passphrase(
                    passphrase_file.as_deref(),
                    passphrase_env.as_deref(),
                )?)
            } else {
                None
            };
            let report = crate::vault::restore_catalog_snapshot_with_options(
                &located_config(&config)?,
                &snapshot,
                sha256.as_deref(),
                passphrase.as_deref().map(Vec::as_slice),
                |_, _| {},
            )?;
            show(&view, &report, true, |report| {
                crate::present::render_catalog_restore(report, view.color, view.columns)
            })
        }
        SetupCommand::Settings {
            config,
            action,
            inspect_only,
        } => match action {
            None => {
                let located = report_config(&config, inspect_only)?;
                let usage = crate::vault::stored_bytes(&located);
                let stored = if inspect_only {
                    Some(usage?)
                } else {
                    usage.ok()
                };
                let settings = crate::settings::view(&config, &located, stored);
                show(&view, &settings, true, |settings| {
                    crate::present::render_settings(settings, view.color, view.columns)
                })
            }
            Some(_) if inspect_only => Err(Error::new(
                "invalid_usage",
                "settings --inspect-only cannot change settings",
            )),
            Some(SettingsAction::Set { name, value }) => {
                let change = crate::settings::set(&config, &name, &value)?;
                show(&view, &change, true, |change| {
                    crate::present::render_setting_change(change, view.color, view.columns)
                })
            }
            Some(SettingsAction::Preset { name }) => {
                let change = crate::settings::apply_preset(&config, &name)?;
                show(&view, &change, true, |change| {
                    crate::present::render_preset_change(change, view.color, view.columns)
                })
            }
        },
        SetupCommand::Brief {
            config,
            inspect_only,
        } => {
            let report = crate::vault::brief(&report_config(&config, inspect_only)?)?;
            show(&view, &report, true, |r| {
                crate::present::render_brief(r, view.color, view.columns)
            })
        }
        SetupCommand::ReplicaBudget {
            config,
            available_bytes,
        } => {
            use crate::vault::replica_budget;
            let report = replica_budget::build(&located_config(&config)?, available_bytes)?;
            show(&view, &report, true, replica_budget::render)
        }
        SetupCommand::Cluster {
            config,
            inspect_only,
        } => {
            let report = crate::vault::cluster(&report_config(&config, inspect_only)?)?;
            show(&view, &report, true, |r| {
                crate::present::render_cluster(r, view.columns)
            })
        }
        SetupCommand::Explain {
            config,
            ollama,
            port,
            send_local,
        } => {
            let mut located = located_config(&config)?;
            located.inspect_only = true;
            // Finish the local inspection and release the writer lock before inference.
            let brief = crate::vault::brief(&located)?;
            let report = crate::ollama::explain(brief, ollama, port, send_local)?;
            show(&view, &report, report.failure.is_none(), |r| {
                crate::present::render_explanation(r, view.color, view.columns)
            })
        }
        SetupCommand::Alerts {
            config,
            fail_on_open,
            inspect_only,
        } => {
            let report = crate::vault::alerts(&report_config(&config, inspect_only)?)?;
            show(
                &view,
                &report,
                !fail_on_open || report.open_count == 0,
                |r| crate::present::render_alerts(r, view.color, view.columns),
            )
        }
        SetupCommand::Status {
            config,
            inspect_only,
        } => {
            let located = report_config(&config, inspect_only)?;
            let status = crate::vault::overview(&located)?;
            show(&view, &status, true, |status| {
                crate::present::render_overview(status, view.color, view.columns)
            })
        }
        SetupCommand::Update {
            config,
            check,
            yes,
            version,
        } => {
            let report = crate::update::run_routed(
                &crate::update::UpdateOptions {
                    check,
                    yes,
                    version,
                    ..Default::default()
                },
                network_proxy(config)?.as_deref(),
            )?;
            show(&view, &report, true, |report| {
                crate::present::render_update(report, view.color, view.columns)
            })
        }
        SetupCommand::Mcp {
            config,
            print_config,
        } => {
            if let Some(harness) = print_config {
                let cfg_opt = if config.exists() {
                    Some(config.as_path())
                } else {
                    None
                };
                let snippet = crate::mcp::print_harness_config(&harness, cfg_opt)?;
                if view.text {
                    let cmd = snippet["command"].as_str().unwrap_or("");
                    let json_pretty = serde_json::to_string_pretty(&snippet["config"])
                        .unwrap_or_else(|_| "{}".into());
                    let note = snippet["note"].as_str().unwrap_or("");
                    Ok(CommandOutput::Text {
                        body: format!(
                            "MCP config ({}):\n  {cmd}\n\n{json_pretty}\n\n{note}",
                            snippet["harness"].as_str().unwrap_or(&harness)
                        ),
                        ok: true,
                    })
                } else {
                    Ok(CommandOutput::Json(snippet))
                }
            } else {
                Err(Error::new(
                    "mcp_stdio_only",
                    "run `modelprepper mcp` directly over stdio",
                ))
            }
        }
        SetupCommand::Languages { lang } => {
            let report = crate::i18n::languages_report(lang.as_deref());
            show(&view, &report, true, crate::present::render_languages)
        }
        SetupCommand::Tui { config, tab, once } => {
            let parsed_tab = crate::tui::TuiTab::parse(&tab)?;
            if !once {
                return Err(Error::new(
                    "tui_stdio_only",
                    "run `modelprepper tui` directly over stdio, or pass `--once`",
                ));
            }
            let loaded = crate::vault::locate(&Config::parse(&read_text(&config)?)?, &config)?;
            let snapshot = crate::tui::TuiSnapshot::load(&loaded)?;
            let screen = crate::tui::render_screen(&snapshot, parsed_tab, "", false);
            if view.text {
                Ok(CommandOutput::Text {
                    body: screen,
                    ok: true,
                })
            } else {
                let value = serde_json::json!({
                    "schema_version": 1,
                    "tab": parsed_tab.label().to_ascii_lowercase(),
                    "screen": screen,
                    "overview": snapshot.overview,
                    "alerts": snapshot.alerts,
                    "protected": snapshot.protected,
                    "retention": snapshot.retention,
                    "tool_links": snapshot.tool_links,
                });
                Ok(CommandOutput::Json(value))
            }
        }
        SetupCommand::Config {
            command:
                ConfigCommand::Init {
                    output,
                    catalog,
                    volume,
                },
        } => {
            let config = Config::default_for(catalog, volume);
            config.validate()?;
            if let Some(parent) = output.parent().filter(|dir| !dir.as_os_str().is_empty()) {
                crate::vault::check_path(parent)?;
                std::fs::create_dir_all(parent).map_err(|e| {
                    Error::new("config_write_failed", format!("{}: {e}", parent.display()))
                })?;
            }
            crate::vault::check_path(&output)?;
            let text = toml::to_string_pretty(&config)
                .map_err(|e| Error::new("invalid_config", e.to_string()))?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
                .map_err(|e| {
                    Error::new("config_write_failed", format!("{}: {e}", output.display()))
                })?;
            file.write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|e| Error::new("config_write_failed", e.to_string()))?;
            let body = json!({"schema_version": 1, "status": "config_created", "path": output, "vault_initialized": false});
            if view.text {
                Ok(CommandOutput::Text {
                    body: crate::present::render_config_created(&output, view.color, view.columns),
                    ok: true,
                })
            } else {
                Ok(CommandOutput::Json(body))
            }
        }
        SetupCommand::Config {
            command: ConfigCommand::Check { config: path },
        } => {
            let config = Config::parse(&read_text(&path)?)?;
            let body = json!({"schema_version": 1, "status": "config_valid", "watch_count": config.watches.len(), "volume_count": config.volumes.len()});
            if view.text {
                Ok(CommandOutput::Text {
                    body: crate::present::render_config_check(
                        config.watches.len(),
                        config.volumes.len(),
                        view.color,
                        view.columns,
                    ),
                    ok: true,
                })
            } else {
                Ok(CommandOutput::Json(body))
            }
        }
    }
}

#[inline(never)]
fn execute_local_copies(cmd: LocalCopiesCommand, quiet: bool, view: View) -> Result<CommandOutput> {
    match cmd {
        LocalCopiesCommand::VerifyLocal {
            config,
            plan,
            repo,
            revision,
            path,
        } => verify_local(&view, quiet, config, plan, repo, revision, path),
        LocalCopiesCommand::ToolGuide { topic } => {
            let report = crate::tool_guide::cli_report(topic.as_deref())?;
            show(&view, &report, true, crate::present::render_tool_guide)
        }
        LocalCopiesCommand::RestoreTools {
            config,
            plan,
            parent,
            confirm,
        } => {
            let report = crate::vault::restore_tools(
                &located_config(&config)?,
                &plan,
                &parent,
                confirm.as_deref(),
            )?;
            show(&view, &report, true, crate::present::render_tool_restore)
        }
        LocalCopiesCommand::KeepTools {
            config,
            path,
            name,
            confirm,
        } => {
            let report = crate::vault::keep_tools(
                &located_config(&config)?,
                &path,
                &name,
                confirm.as_deref(),
            )?;
            show(&view, &report, true, |report| {
                crate::present::render_tools(report)
            })
        }
        LocalCopiesCommand::LinkTools {
            config,
            plan,
            tools,
            note,
            remove,
        } => {
            let located = located_config(&config)?;
            let report = if remove {
                crate::vault::unlink_tools(&located, &plan, &tools)?
            } else {
                crate::vault::link_tools(&located, &plan, &tools, note.as_deref())?
            };
            show(
                &view,
                &report,
                true,
                crate::present::render_tool_link_change,
            )
        }
        LocalCopiesCommand::ToolLinks {
            config,
            plan,
            verify,
        } => {
            let report =
                crate::vault::tool_links(&located_config(&config)?, plan.as_deref(), verify)?;
            let ok = report.all_verified.unwrap_or(true);
            show(&view, &report, ok, crate::present::render_tool_links)
        }
        LocalCopiesCommand::Protect {
            config,
            plan,
            reason,
            remove,
        } => {
            let located = located_config(&config)?;
            let report = if remove {
                crate::vault::unprotect_plan(&located, &plan)?
            } else {
                crate::vault::protect_plan(&located, &plan, reason.as_deref())?
            };
            show(&view, &report, true, crate::present::render_protect_change)
        }
        LocalCopiesCommand::Protected { config } => {
            let report = crate::vault::protected_plans(&located_config(&config)?)?;
            show(&view, &report, true, crate::present::render_protected)
        }
        LocalCopiesCommand::RetentionPreview {
            config,
            mode,
            keep_revisions,
            stash_cap,
        } => {
            let located = located_config(&config)?;
            let defaults = crate::vault::RetentionPolicy::default_for(&located);
            let parsed_mode = match mode.as_deref() {
                Some(raw) => crate::vault::RetentionMode::parse(raw)?,
                None => defaults.mode,
            };
            let keep_revisions = keep_revisions.unwrap_or(defaults.keep_revisions);
            let stash_cap_bytes = match stash_cap.as_deref() {
                Some(raw) => crate::settings::parse_size(raw, false)?,
                None => defaults.stash_cap_bytes,
            };
            let report = crate::vault::retention_preview(
                &located,
                crate::vault::RetentionPolicy {
                    mode: parsed_mode,
                    keep_revisions,
                    stash_cap_bytes,
                },
            )?;
            show(
                &view,
                &report,
                true,
                crate::present::render_retention_preview,
            )
        }
        LocalCopiesCommand::VerifyLocator {
            config,
            plan,
            manifest,
            index,
        } => match (manifest, index) {
            (Some(manifest), None) => {
                let report = crate::locator::qualify_file(&manifest, &config, plan.as_deref())?;
                let ok = report.coverage == "complete_digest_match";
                show(
                    &view,
                    &report,
                    ok,
                    crate::present::render_locator_qualification,
                )
            }
            (None, Some(index)) => {
                let report = crate::locator::qualify_index_file(&index, &config, plan.as_deref())?;
                let ok = report.complete_match_count > 0 && !report.false_redundancy;
                show(&view, &report, ok, crate::present::render_locator_index)
            }
            _ => Err(Error::new(
                "invalid_usage",
                "provide either --manifest <file> or --index <file>",
            )),
        },
        LocalCopiesCommand::Runner {
            config,
            plan,
            target,
        } => {
            let parsed = crate::runner::RunnerTarget::parse(&target)?;
            let handoff = crate::runner::handoff(&located_config(&config)?, &plan, parsed)?;
            show(&view, &handoff, true, |h| {
                crate::present::render_runner_handoff(h, view.columns)
            })
        }
        LocalCopiesCommand::InspectGguf {
            bundle,
            template_sha256,
        } => {
            let report = crate::vault::inspect_gguf(&bundle, template_sha256.as_deref())?;
            show(&view, &report, report.status == "inspected", |report| {
                crate::present::render_inspection(report, view.columns)
            })
        }
        LocalCopiesCommand::InspectSafetensors { bundle } => {
            let report = crate::vault::inspect_safetensors(&bundle)?;
            show(&view, &report, report.status == "inspected", |report| {
                crate::present::render_safetensors_inspection(report, view.columns)
            })
        }
        LocalCopiesCommand::Scrub {
            config,
            max_bytes,
            oldest_first,
        } => {
            let limit = max_bytes
                .as_deref()
                .map(|raw| crate::settings::parse_size(raw, false))
                .transpose()?;
            let report = crate::vault::scrub(&located_config(&config)?, limit, oldest_first)?;
            show(&view, &report, report.ok, |report| {
                crate::present::render_scrub(report, view.columns)
            })
        }
        LocalCopiesCommand::Repair {
            config,
            plan,
            from_replica,
            to_replica,
        } => {
            let report = crate::vault::repair(
                &located_config(&config)?,
                &plan,
                from_replica.as_deref(),
                to_replica.as_deref(),
            )?;
            show(&view, &report, true, |report| {
                crate::present::render_repair(report, view.columns)
            })
        }
        LocalCopiesCommand::Parity { action } => execute_parity(action, view),
        LocalCopiesCommand::Sign { action } => execute_sign(action, view),
        LocalCopiesCommand::ViewExport {
            config,
            plan,
            output,
        } => {
            let report = crate::vault::export_view(&located_config(&config)?, &plan, &output)?;
            show(&view, &report, true, |r| {
                crate::present::render_view_export(r, view.columns)
            })
        }
        LocalCopiesCommand::RuntimeRelease { action } => execute_runtime_release(action, view),
        LocalCopiesCommand::ExportBagit {
            config,
            plan,
            output,
        } => {
            let report = crate::vault::export_bagit(&located_config(&config)?, &plan, &output)?;
            show(&view, &report, true, |report| {
                crate::present::render_bagit_export(report, view.columns)
            })
        }
        LocalCopiesCommand::VerifyBagit { bag } => {
            let report = crate::vault::verify_bagit(&bag)?;
            show(&view, &report, report.ok, |report| {
                crate::present::render_bagit_verification(report, view.columns)
            })
        }
        LocalCopiesCommand::ImportBagit {
            config,
            bag,
            volume,
        } => {
            let report =
                crate::vault::import_bagit(&located_config(&config)?, &bag, volume.as_deref())?;
            show(&view, &report, true, |report| {
                crate::present::render_import(report, view.color, view.columns)
            })
        }
        LocalCopiesCommand::VaultDiff { left, right } => {
            let report = crate::vault::vault_diff(&left, &right)?;
            show(&view, &report, true, |report| {
                crate::present::render_vault_diff(report, view.columns)
            })
        }
        LocalCopiesCommand::VerifySealed {
            config,
            plan,
            volume,
            target_free,
        } => {
            let free = target_free
                .as_deref()
                .map(|raw| crate::settings::parse_size(raw, false))
                .transpose()?;
            let mut report = crate::vault::verify_sealed_on_volume(
                &located_config(&config)?,
                &plan,
                volume.as_deref(),
            )?;
            if let Some(free) = free {
                report.compare_storage(free);
            }
            show(&view, &report, report.matched, |report| {
                crate::present::render_sealed(report, view.color, view.columns)
            })
        }
        LocalCopiesCommand::Adopt {
            config,
            plan,
            path,
            move_source,
            copy: _,
            dedup,
        } => adopt_local(&view, quiet, &config, &plan, &path, move_source, dedup),
        LocalCopiesCommand::Fetch {
            config,
            plan,
            stage,
        } => {
            let located = located_config(&config)?;
            let stage = stage.unwrap_or_else(|| located.stage_dir());
            let seal = crate::vault::fetch(&located, &plan, &stage)?;
            show(&view, &seal, true, |seal| {
                crate::present::render_seal(seal, view.color, view.columns)
            })
        }
        LocalCopiesCommand::Replica {
            config,
            plan,
            volume,
        } => {
            let replica = crate::vault::replica(&located_config(&config)?, &plan, &volume)?;
            show(&view, &replica, true, |replica| {
                crate::present::render_replica(replica, view.color, view.columns)
            })
        }
        LocalCopiesCommand::Rebuild { config } => {
            let rebuilt = crate::vault::rebuild(&located_config(&config)?)?;
            show(&view, &rebuilt, rebuilt.status == "rebuilt", |rebuilt| {
                crate::present::render_rebuild(rebuilt, view.color, view.columns)
            })
        }
        LocalCopiesCommand::Import {
            config,
            path,
            repo,
            revision,
            volume,
        } => {
            let imported = crate::vault::import_baseline(
                &located_config(&config)?,
                &path,
                &repo,
                &revision,
                &volume,
            )?;
            show(&view, &imported, true, |imported| {
                crate::present::render_import(imported, view.color, view.columns)
            })
        }
        LocalCopiesCommand::Local { command } => match command {
            LocalCommand::List {
                ollama_dir,
                config,
                format,
            } => list_local(&view, ollama_dir, config, format),
        },
    }
}

#[inline(never)]
fn execute_parity(action: ParityAction, view: View) -> Result<CommandOutput> {
    match action {
        ParityAction::Create {
            config,
            plan,
            redundancy_percent,
        } => {
            let report =
                crate::vault::parity_create(&located_config(&config)?, &plan, redundancy_percent)?;
            show(&view, &report, true, |report| {
                crate::present::render_parity_create(report, view.columns)
            })
        }
        ParityAction::Verify { config, plan } => {
            let report = crate::vault::parity_verify(&located_config(&config)?, &plan)?;
            show(&view, &report, report.ok, |report| {
                crate::present::render_parity_report(report, view.columns)
            })
        }
        ParityAction::Repair { config, plan } => {
            let report = crate::vault::parity_repair(&located_config(&config)?, &plan)?;
            show(&view, &report, true, |report| {
                crate::present::render_parity_repair(report, view.columns)
            })
        }
    }
}

#[inline(never)]
fn execute_sign(action: SignAction, view: View) -> Result<CommandOutput> {
    match action {
        SignAction::Keygen { output, algorithm } => {
            let alg = crate::vault::SignatureAlgorithm::parse(&algorithm)?;
            let report = crate::vault::keygen_with_algorithm(&output, alg)?;
            show(&view, &report, true, |r| {
                crate::present::render_keygen(r, view.columns)
            })
        }
        SignAction::Bundle {
            config,
            plan,
            key,
            renew,
        } => {
            let report = crate::vault::sign_bundle_with_options(
                &located_config(&config)?,
                &plan,
                &key,
                renew,
            )?;
            show(&view, &report, true, |r| {
                crate::present::render_bundle_sign(r, view.columns)
            })
        }
        SignAction::Verify {
            bundle,
            public_key,
            policy,
            trust_anchor,
        } => {
            let policy = crate::vault::SignaturePolicy::parse(&policy)?;
            let report = crate::vault::verify_bundle_signature_with_options(
                &bundle,
                public_key.as_deref(),
                policy,
                trust_anchor.as_deref(),
            )?;
            show(&view, &report, report.ok, |r| {
                crate::present::render_bundle_verify_sig(r, view.columns)
            })
        }
        SignAction::Drill {
            recipe,
            key,
            output,
        } => {
            let report = crate::readiness::sign_drill_recipe(&recipe, &key, &output)?;
            show(&view, &report, true, |r| {
                crate::present::render_drill_sign(r, view.columns)
            })
        }
        SignAction::InspectOms { envelope } => {
            let report = crate::vault::inspect_oms_envelope(&envelope)?;
            show(&view, &report, true, |r| {
                crate::present::render_oms_inspection(r, view.columns)
            })
        }
    }
}

#[inline(never)]
fn execute_runtime_release(action: RuntimeReleaseAction, view: View) -> Result<CommandOutput> {
    match action {
        RuntimeReleaseAction::Preview { repo, tag } => {
            let report = crate::runtime_release::preview(&repo, &tag)?;
            show(&view, &report, true, |r| {
                crate::present::render_runtime_release_preview(r, view.columns)
            })
        }
        RuntimeReleaseAction::Inspect {
            config,
            snapshot,
            repo,
            tag,
        } => {
            let report = if let Some(snap) = snapshot {
                crate::runtime_release::inspect_snapshot(&snap, repo.as_deref(), tag.as_deref())?
            } else {
                let (Some(r), Some(t)) = (repo.as_deref(), tag.as_deref()) else {
                    return Err(Error::new(
                        "invalid_arguments",
                        "provide --snapshot or both --repo and --tag",
                    ));
                };
                let proxy = network_proxy(config)?;
                crate::runtime_release::inspect_live(proxy.as_deref(), r, t)?
            };
            show(&view, &report, true, |r| {
                crate::present::render_runtime_release(r, view.columns)
            })
        }
    }
}

#[inline(never)]
fn execute_preview(cmd: PreviewCommand, _quiet: bool, view: View) -> Result<CommandOutput> {
    match cmd {
        PreviewCommand::Plan {
            config,
            inventory,
            available_bytes,
            select,
        } => {
            let config = Config::parse(&read_text(&config)?)?;
            let inventory = Inventory::parse(&read_text(&inventory)?)?;
            let plan = crate::build_plan_selecting(&config, &inventory, available_bytes, &select)?;
            show(&view, &plan, true, |plan| {
                crate::present::render_plan(plan, view.color, view.columns)
            })
        }
        PreviewCommand::Budget { config, request } => {
            let config = Config::parse(&read_text(&config)?)?;
            let report = crate::budget::report_json(&config, &read_text(&request)?)?;
            show(&view, &report, true, |report| {
                crate::present::render_budget(report, view.color, view.columns)
            })
        }
        PreviewCommand::Kit { config, kit } => {
            let config = Config::parse(&read_text(&config)?)?;
            let text = read_text(&kit)?;
            let parsed = crate::kit::parse(&text)?;
            let kit_dir = kit.parent().unwrap_or_else(|| Path::new("."));
            let report =
                crate::kit::report(&config, &parsed, &|path| load_kit_evidence(kit_dir, path))?;
            show(&view, &report, true, |report| {
                crate::present::render_kit(report, view.color, view.columns)
            })
        }
        PreviewCommand::Collection { command } => execute_collection(command, view),
        PreviewCommand::Discover { file, after, limit } => {
            let report = crate::discover::search(&read_text(&file)?, after.as_deref(), limit)?;
            show(&view, &report, true, |report| {
                crate::present::render_discovery(report, view.color, view.columns)
            })
        }
        PreviewCommand::Survival(inputs) => {
            let report = crate::survival::inspect(inputs)?;
            show(&view, &report, true, crate::survival::render)
        }
        PreviewCommand::Readiness {
            recipe,
            path,
            full_hash,
            evidence_log,
            public_key,
            signature_policy,
            trust_anchor,
            runtime_root,
        } => {
            let recipe = crate::readiness::Recipe::parse(&read_text(&recipe)?)?;
            let policy = crate::vault::SignaturePolicy::parse(&signature_policy)?;
            let report = crate::readiness::preflight_with_policy(
                &recipe,
                &path,
                runtime_root.as_deref(),
                full_hash,
                evidence_log.as_deref(),
                public_key.as_deref(),
                policy,
                trust_anchor.as_deref(),
            )?;
            let log_ok = report.evidence_log.as_ref().is_none_or(|log| log.matched());
            show(&view, &report, log_ok, |report| {
                crate::present::render_readiness(report, view.color, view.columns)
            })
        }
    }
}

#[inline(never)]
fn execute_collection(command: CollectionAction, view: View) -> Result<CommandOutput> {
    match command {
        CollectionAction::Preview { file } => {
            let report = crate::collection::preview(&read_text(&file)?)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection(report, view.color, view.columns)
            })
        }
        CollectionAction::Store { config, file } => {
            let report = crate::collection::store(&located_config(&config)?, &read_text(&file)?)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection(report, view.color, view.columns)
            })
        }
        CollectionAction::List {
            config,
            after,
            limit,
        } => {
            let report =
                crate::collection::list(&located_config(&config)?, after.as_deref(), limit)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection_list(report, view.color, view.columns)
            })
        }
        CollectionAction::Show { config, name } => {
            let report = crate::collection::show(&located_config(&config)?, &name)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection(report, view.color, view.columns)
            })
        }
        CollectionAction::Remove { config, name } => {
            let report = crate::collection::remove(&located_config(&config)?, &name)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection(report, view.color, view.columns)
            })
        }
        CollectionAction::Diff { config, file } => {
            let report = crate::collection::diff(&located_config(&config)?, &read_text(&file)?)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection_diff(report, view.color, view.columns)
            })
        }
        CollectionAction::Export {
            config,
            name,
            output,
        } => {
            let report = crate::collection::export(&located_config(&config)?, &name, &output)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection_export(report, view.color, view.columns)
            })
        }
        CollectionAction::Select { config, name, file } => {
            let report =
                crate::collection::select(&located_config(&config)?, &name, &read_text(&file)?)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection_selection(report, view.color, view.columns)
            })
        }
        CollectionAction::Custody { config, name } => {
            let report = crate::collection::custody(&located_config(&config)?, &name)?;
            show(&view, &report, true, |report| {
                crate::present::render_collection_custody(report, view.color, view.columns)
            })
        }
    }
}

#[inline(never)]
fn execute_watches(
    cmd: WatchCommand,
    _quiet: bool,
    view: View,
    runner: &mut dyn crate::schedule::HostRunner,
) -> Result<CommandOutput> {
    match cmd {
        WatchCommand::Watch {
            config,
            stage,
            journal_events,
            require_data_uuid,
        } => {
            if let Some(uuid) = require_data_uuid {
                crate::schedule::require_data_mount(&uuid, runner)?;
            }
            if journal_events {
                eprintln!("modelprepper-watch-v1 started");
            }
            let result = located_config(&config).and_then(|located| {
                let stage = stage.unwrap_or_else(|| located.stage_dir());
                crate::vault::run_watches(&located, &stage)
            });
            if journal_events {
                let outcome = match &result {
                    Ok(r) if !r.ok => "failed",
                    Ok(r) if r.entries.is_empty() => "empty",
                    Ok(_) => "succeeded",
                    Err(_) => "failed",
                };
                eprintln!("modelprepper-watch-v1 {outcome}");
            }
            let report = result?;
            show(&view, &report, report.ok, |report| {
                crate::present::render_watch(report, view.color, view.columns)
            })
        }
    }
}

#[inline(never)]
fn execute_schedule(
    cmd: ScheduleCommand,
    view: View,
    runner: &mut dyn crate::schedule::HostRunner,
    unit_dir: Option<&Path>,
) -> Result<CommandOutput> {
    match cmd {
        ScheduleCommand::Schedule { command } => schedule_action(&view, command, runner, unit_dir),
    }
}

fn schedule_action(
    view: &View,
    command: ScheduleAction,
    runner: &mut dyn crate::schedule::HostRunner,
    unit_dir: Option<&Path>,
) -> Result<CommandOutput> {
    let host = crate::schedule::current_host();
    let directory =
        || unit_dir.map_or_else(|| default_unit_dir(host), |path| Ok(path.to_path_buf()));
    let report = match command {
        ScheduleAction::SystemHealth { data_uuid } => {
            if !cfg!(target_os = "linux") {
                return Err(Error::new(
                    "unsupported_host",
                    "System service health requires Linux.",
                ));
            }
            let report = crate::schedule::system_health(&data_uuid, runner)?;
            return show(view, &report, report.inspected(), |r| r.render());
        }
        ScheduleAction::Preview { config, stage } => crate::schedule::preview(&schedule_plan(
            &config,
            stage.as_deref(),
            &directory()?,
            None,
        )?)?,
        ScheduleAction::Install {
            config,
            stage,
            preview,
        } => crate::schedule::install(
            &schedule_plan(&config, stage.as_deref(), &directory()?, None)?,
            &preview,
            runner,
        )?,
        ScheduleAction::Remove => {
            crate::schedule::remove(host, &directory()?, schedule_uid(), runner)?
        }
        ScheduleAction::Status { config, stage } => {
            let status = crate::schedule::status(
                &schedule_plan(&config, stage.as_deref(), &directory()?, None)?,
                runner,
            )?;
            return show(view, &status, true, |status| {
                crate::present::render_schedule_status(status, view.color, view.columns)
            });
        }
        ScheduleAction::Pause => {
            crate::schedule::pause(host, &directory()?, schedule_uid(), runner)?
        }
        ScheduleAction::Resume => {
            crate::schedule::resume(host, &directory()?, schedule_uid(), runner)?
        }
    };
    show(view, &report, true, |report| {
        crate::present::render_schedule(report, view.color, view.columns)
    })
}

fn check_executable(binary: &Path) -> Result<()> {
    let invalid = || {
        Error::new(
            "schedule_unreadable",
            "Choose an absolute path to an installed ModelPrepper CLI executable.",
        )
    };
    if !binary.is_absolute() {
        return Err(invalid());
    }
    let meta = std::fs::metadata(binary).map_err(|_| invalid())?;
    if !meta.is_file() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Render the timer for a user-selected CLI without executing it or touching the scheduler.
pub fn preview_schedule(config: &Path, binary: &Path) -> Result<crate::schedule::ScheduleReport> {
    check_executable(binary)?;
    let directory = default_unit_dir(crate::schedule::current_host())?;
    crate::schedule::preview(&schedule_plan(config, None, &directory, Some(binary))?)
}

/// Query the host scheduler for a user-selected CLI without modifying or enabling any timer.
pub fn check_schedule_status(
    config: &Path,
    binary: &Path,
) -> Result<crate::schedule::ScheduleStatus> {
    check_executable(binary)?;
    let directory = default_unit_dir(crate::schedule::current_host())?;
    let mut runner = crate::schedule::SystemRunner;
    crate::schedule::status(
        &schedule_plan(config, None, &directory, Some(binary))?,
        &mut runner,
    )
}

fn schedule_plan(
    config: &Path,
    stage: Option<&Path>,
    unit_dir: &Path,
    executable: Option<&Path>,
) -> Result<crate::schedule::SchedulePlan> {
    let source = read_text(config)?;
    let located = crate::vault::locate(&Config::parse(&source)?, config)?;
    let stage = stage.map_or_else(|| located.stage_dir(), Path::to_path_buf);
    let stage = crate::vault::checked_stage(&located, &stage)?;
    let config = std::fs::canonicalize(config)
        .map_err(|error| Error::new("schedule_unreadable", error.to_string()))?;
    let working_directory = config
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::new("schedule_unreadable", "config has no parent directory"))?;
    let binary = executable
        .map_or_else(std::env::current_exe, |p| Ok(p.to_path_buf()))
        .map_err(|error| Error::new("schedule_unreadable", error.to_string()))?;
    let binary = std::fs::canonicalize(&binary).unwrap_or(binary);
    Ok(crate::schedule::SchedulePlan {
        host: crate::schedule::current_host(),
        binary,
        config,
        stage,
        working_directory,
        unit_dir: unit_dir.to_path_buf(),
        uid: schedule_uid(),
        frequency: crate::schedule::Frequency::parse(&located.schedule.frequency)?,
        download_window_utc: located.schedule.download_window_utc,
        watch_count: located.watches.len(),
        config_digest: crate::plan::digest(source.as_bytes()),
    })
}

fn default_unit_dir(host: crate::schedule::Host) -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    crate::schedule::unit_directory(host, home.as_deref(), xdg.as_deref(), local.as_deref())
}

fn schedule_uid() -> u32 {
    #[cfg(target_os = "macos")]
    {
        rustix::process::getuid().as_raw()
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

fn show<T: Serialize>(
    view: &View,
    value: &T,
    ok: bool,
    render: impl FnOnce(&T) -> String,
) -> Result<CommandOutput> {
    if view.text {
        Ok(CommandOutput::Text {
            body: render(value),
            ok,
        })
    } else {
        let mut body = serde_json::to_value(value)
            .map_err(|error| Error::new("output_failed", error.to_string()))?;
        if !ok {
            body["ok"] = Value::Bool(false);
        }
        Ok(CommandOutput::Json(body))
    }
}

fn verify_local(
    view: &View,
    quiet: bool,
    config: Option<PathBuf>,
    plan: Option<String>,
    repo: Option<String>,
    revision: String,
    path: PathBuf,
) -> Result<CommandOutput> {
    // With a saved review, verify exactly its selected set, as adopt does.
    // With --repo, verify what the default fetch profile would select.
    let (inventory, planned) = if let Some(plan) = plan {
        let config = config.unwrap_or_else(crate::settings::default_config_path);
        let review = crate::vault::show_proposal(&located_config(&config)?, &plan)?.review;
        (review.inventory, Some(review.selected_files))
    } else if let Some(repo) = repo {
        (
            crate::hub::resolve_routed(&repo, &revision, network_proxy(config)?.as_deref())?
                .inventory,
            None,
        )
    } else {
        return Err(Error::new(
            "invalid_usage",
            "verify-local needs --repo or both --config and --plan",
        ));
    };
    let mut progress = crate::present::ProgressLine::stderr(
        view.stderr_terminal,
        quiet,
        view.columns,
        inventory.files.len(),
    );
    let admit = |file: &crate::inventory::SourceFile| match &planned {
        Some(selected) => selected.iter().any(|chosen| chosen.path == file.path),
        None => crate::plan::admitted(file),
    };
    crate::vault::check_path(&path)?;
    let report =
        crate::verify::verify_selection(&inventory, &path, &admit, &mut |file, done, total| {
            progress.update("verifying", file, done, total);
        })?;
    if report.ok {
        crate::verify::require_weight(&inventory, &report)?;
    }
    show(view, &report, report.ok, |report| {
        crate::present::render_verification(report, view.color, view.columns)
    })
}

fn adopt_local(
    view: &View,
    quiet: bool,
    config: &Path,
    plan: &str,
    path: &Path,
    move_source: bool,
    dedup: bool,
) -> Result<CommandOutput> {
    let loaded = located_config(config)?;
    let expected = crate::vault::show_proposal(&loaded, plan)
        .map(|proposal| proposal.review.inventory.files.len())
        .unwrap_or(0);
    let mut progress =
        crate::present::ProgressLine::stderr(view.stderr_terminal, quiet, view.columns, expected);
    let outcome = crate::vault::adopt_with_dedup(
        &loaded,
        plan,
        path,
        move_source,
        dedup,
        &mut |phase, file, done, total| progress.update(phase, file, done, total),
    )?;
    match outcome {
        crate::vault::Outcome::Recorded(adoption) => show(view, &adoption, true, |adoption| {
            crate::present::render_adoption(adoption, view.color, view.columns)
        }),
        crate::vault::Outcome::Mismatch(verification) => {
            show(view, &verification, verification.ok, |verification| {
                crate::present::render_verification(verification, view.color, view.columns)
            })
        }
    }
}

fn list_local(
    view: &View,
    ollama_dir: Option<PathBuf>,
    config: Option<PathBuf>,
    format: Option<OutputFormat>,
) -> Result<CommandOutput> {
    let preserved = if let Some(config) = config {
        Some(crate::vault::preserved_digests(&located_config(&config)?)?)
    } else {
        None
    };
    let dirs = match ollama_dir {
        Some(path) => vec![path],
        None => crate::runtime::default_store_dirs(|key| std::env::var(key).ok()),
    };
    let report = crate::runtime::inventory(&dirs, preserved.as_ref())?;
    let text = !view.json
        && match format {
            Some(OutputFormat::Text) => true,
            Some(OutputFormat::Json) => false,
            None => view.text,
        };
    if text {
        Ok(CommandOutput::Text {
            body: crate::present::render_runtime(&report, view.color, view.columns),
            ok: true,
        })
    } else {
        serde_json::to_value(report)
            .map(CommandOutput::Json)
            .map_err(|error| Error::new("output_failed", error.to_string()))
    }
}

fn load_kit_evidence(kit_dir: &Path, path: &str) -> crate::kit::EvidenceLoad {
    if let Err(error) = crate::validation::validate_file_path(path) {
        return crate::kit::EvidenceLoad::Unreadable(error.message);
    }
    match crate::verify::metadata_nofollow(kit_dir, path) {
        Ok(Some(meta)) if meta.is_file() => {}
        Ok(Some(_)) => {
            return crate::kit::EvidenceLoad::Unreadable(
                "evidence path must be a regular file".into(),
            );
        }
        Ok(None) => return crate::kit::EvidenceLoad::Missing,
        Err(error) => return crate::kit::EvidenceLoad::Unreadable(error.message),
    }
    let full = crate::verify::local_path(kit_dir, path);
    match read_text(&full) {
        Ok(text) => {
            crate::kit::EvidenceLoad::Loaded(Box::new(crate::kit::load_evidence_text(&text)))
        }
        Err(error) if error.code == "input_read_failed" => crate::kit::EvidenceLoad::Missing,
        Err(error) => crate::kit::EvidenceLoad::Unreadable(error.message),
    }
}

pub fn read_text(path: &Path) -> Result<String> {
    let file = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound
            && path == crate::settings::default_config_path()
        {
            Error::new(
                "config_not_found",
                format!(
                    "no configuration yet at {}. Preview with modelprepper setup, use config init for separate disks, or pass --config",
                    path.display()
                ),
            )
        } else {
            Error::new("input_read_failed", format!("{}: {e}", path.display()))
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::new("input_read_failed", e.to_string()))?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(Error::new(
            "input_too_large",
            "input exceeds the 2 MiB metadata limit",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| Error::new("invalid_encoding", "input must be UTF-8"))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}
