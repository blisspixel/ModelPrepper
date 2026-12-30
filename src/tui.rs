//! Keyboard-first read-only terminal overview (`modelprepper tui`, Wave 63/68).
//!
//! Renders local vault state across six tabs (`Overview`, `Models`, `Alerts`,
//! `Protected`, `Retention`, `Tools`) using the exact same core Rust reports as the
//! CLI and desktop app. Strictly read-only and offline: never approves transfers,
//! contacts the network, or deletes files.

use crate::present::{human_pair, sanitize_terminal, short_id};
use crate::vault::{
    self, Alerts, Overview, ProtectedReport, RetentionMode, RetentionPolicy,
    RetentionPreviewReport, ToolLinksReport,
};
use crate::{Config, Error, Result};
use std::io::{self, BufRead, Write};
use std::path::Path;

const MAX_CMD_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuiTab {
    Overview,
    Models,
    Alerts,
    Protected,
    Retention,
    Tools,
}

impl TuiTab {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "overview" => Ok(Self::Overview),
            "2" | "models" => Ok(Self::Models),
            "3" | "alerts" => Ok(Self::Alerts),
            "4" | "protected" => Ok(Self::Protected),
            "5" | "retention" => Ok(Self::Retention),
            "6" | "tools" => Ok(Self::Tools),
            other => Err(Error::new(
                "invalid_tui_tab",
                format!(
                    "unknown tab `{other}`; expected overview, models, alerts, protected, retention, or tools"
                ),
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Models => "Models",
            Self::Alerts => "Alerts",
            Self::Protected => "Protected",
            Self::Retention => "Retention",
            Self::Tools => "Tools",
        }
    }
}

pub struct TuiSnapshot {
    pub overview: Overview,
    pub alerts: Alerts,
    pub protected: ProtectedReport,
    pub retention: RetentionPreviewReport,
    pub tool_links: ToolLinksReport,
}

impl TuiSnapshot {
    pub fn load(config: &Config) -> Result<Self> {
        let mut inspection = config.clone();
        inspection.inspect_only = true;
        let config = &inspection;
        let overview = vault::overview(config)?;
        let alerts = vault::alerts(config)?;
        let protected = vault::protected_plans(config)?;
        let policy = RetentionPolicy::default_for(config);
        let retention = vault::retention_preview(config, policy)?;
        let tool_links = vault::tool_links(config, None, false)?;
        Ok(Self {
            overview,
            alerts,
            protected,
            retention,
            tool_links,
        })
    }
}

/// Render one complete read-only terminal screen for `tab` and optional `filter`.
pub fn render_screen(snap: &TuiSnapshot, tab: TuiTab, filter: &str, show_help: bool) -> String {
    let mut lines = Vec::new();
    let tabs = [
        (TuiTab::Overview, "1:Overview"),
        (TuiTab::Models, "2:Models"),
        (TuiTab::Alerts, "3:Alerts"),
        (TuiTab::Protected, "4:Protected"),
        (TuiTab::Retention, "5:Retention"),
        (TuiTab::Tools, "6:Tools"),
    ];
    let bar: Vec<String> = tabs
        .into_iter()
        .map(|(t, label)| {
            if t == tab {
                format!("[*{label}*]")
            } else {
                format!(" {label} ")
            }
        })
        .collect();
    lines.push("ModelPrepper Terminal View (read-only, offline)".into());
    lines.push(bar.join(" "));
    let divider = "-".repeat(crate::present::columns().saturating_sub(2).clamp(24, 78));
    lines.push(divider.clone());

    if show_help {
        lines.push("Keyboard commands:".into());
        lines.push(
            "  1-6         Switch tab (Overview, Models, Alerts, Protected, Retention, Tools)"
                .into(),
        );
        lines.push("  /<text>     Filter Models by repo, volume, revision, or 'protected'".into());
        lines.push("  c           Clear active filter".into());
        lines.push("  m           Toggle retention preview mode (keep-all / make-room)".into());
        lines.push("  r           Reload local catalog state from disk".into());
        lines.push("  h or ?      Toggle this help panel".into());
        lines.push("  q           Quit".into());
        lines.push(divider.clone());
    }

    match tab {
        TuiTab::Overview => render_overview_tab(&snap.overview, &mut lines),
        TuiTab::Models => render_models_tab(&snap.overview, filter, &mut lines),
        TuiTab::Alerts => render_alerts_tab(&snap.alerts, &mut lines),
        TuiTab::Protected => render_protected_tab(&snap.protected, &mut lines),
        TuiTab::Retention => render_retention_tab(&snap.retention, &mut lines),
        TuiTab::Tools => render_tools_tab(&snap.tool_links, &mut lines),
    }

    lines.push(divider);
    lines.push(format!(
        "Tab: {}  |  Keys: 1-6 tab  /text filter  c clear  m mode  r refresh  ? help  q quit",
        tab.label()
    ));
    lines.join("\n")
}

fn render_overview_tab(overview: &Overview, lines: &mut Vec<String>) {
    lines.push(format!(
        "Vault: {}   Route: {}",
        sanitize_terminal(&short_id(&overview.vault_id)),
        sanitize_terminal(overview.network_route)
    ));
    lines.push(format!(
        "Originals: {}   Protected: {}   Optional backups: {}   Single copy: {}   Watches: {}   Open alerts: {}   History gaps: {}",
        overview.summary.originals,
        overview.summary.protected_originals,
        overview.summary.backup_copies,
        overview.summary.originals_without_backup,
        overview.summary.watch_count,
        overview.summary.open_alerts,
        overview.unknown_upstream_history.len()
    ));
    lines.push(format!(
        "Schedule frequency: {}   Download window (UTC): {}",
        sanitize_terminal(overview.summary.check_frequency),
        sanitize_terminal(&overview.summary.download_window_utc)
    ));
    lines.push(String::new());
    lines.push("Volumes:".into());
    for vol in &overview.volumes {
        let free = vol
            .available_bytes
            .map_or_else(|| "unknown".into(), human_pair);
        lines.push(format!(
            "  - {}  [{}]  free: {}",
            sanitize_terminal(&vol.label),
            vol.state,
            free
        ));
    }
}

fn render_models_tab(overview: &Overview, filter: &str, lines: &mut Vec<String>) {
    let query = filter.trim().to_ascii_lowercase();
    if !query.is_empty() {
        lines.push(format!("Filter: {}", sanitize_terminal(&query)));
    }
    let mut shown = 0usize;
    for copy in &overview.preserved {
        let pinned = overview.protected.iter().any(|p| p.plan_id == copy.plan_id);
        let haystack = format!(
            "preserved {} {} {} {} {} {}",
            if pinned { "protected" } else { "" },
            copy.repo_id,
            copy.volume_label,
            copy.provenance,
            copy.resolved_revision,
            copy.plan_id
        )
        .to_ascii_lowercase();
        if !query.is_empty() && !query.split_whitespace().all(|w| haystack.contains(w)) {
            continue;
        }
        shown += 1;
        let badge = if pinned { " [Protected]" } else { "" };
        lines.push(format!(
            "  * {}{}  ({})  vol: {}  {}",
            sanitize_terminal(&copy.repo_id),
            badge,
            sanitize_terminal(&short_id(&copy.resolved_revision)),
            sanitize_terminal(&copy.volume_label),
            sanitize_terminal(&copy.provenance)
        ));
    }
    if shown == 0 {
        lines.push("  (no preserved copies match)".into());
    }
}

fn render_alerts_tab(alerts: &Alerts, lines: &mut Vec<String>) {
    lines.push(format!(
        "Open publisher access alerts: {} (offline catalog records only)",
        alerts.open_count
    ));
    if !alerts.unknown_upstream_history.is_empty() {
        lines.push(format!(
            "  Warning: {} recovered repository(ies) have unknown upstream history.",
            alerts.unknown_upstream_history.len()
        ));
    }
    if alerts.alerts.is_empty() {
        lines.push("  No unresolved publisher alerts recorded.".into());
        return;
    }
    for ev in &alerts.alerts {
        lines.push(format!(
            "  ! {} ({})  kind: {}  seen {}x  copies: {}",
            sanitize_terminal(&ev.repo_id),
            sanitize_terminal(&ev.requested_revision),
            sanitize_terminal(&ev.kind),
            ev.observations,
            ev.local_copies
        ));
    }
    if alerts
        .alerts
        .iter()
        .any(vault::UpstreamEvent::suggest_backup)
    {
        lines.push("  Optional backup if space allows. Check modelprepper replica-budget.".into());
    }
}

fn render_protected_tab(protected: &ProtectedReport, lines: &mut Vec<String>) {
    lines.push(format!(
        "Explicitly protected revisions: {}",
        protected.protected.len()
    ));
    if protected.protected.is_empty() {
        lines.push("  None pinned yet. Every saved model stays kept by default.".into());
        return;
    }
    for item in &protected.protected {
        let reason = if item.reason.is_empty() {
            String::new()
        } else {
            format!("  reason: {}", sanitize_terminal(&item.reason))
        };
        lines.push(format!(
            "  # {} ({})  vol: {}{}",
            sanitize_terminal(&item.repo_id),
            sanitize_terminal(&short_id(&item.plan_id)),
            sanitize_terminal(&item.volume_label),
            reason
        ));
    }
}

fn render_retention_tab(ret: &RetentionPreviewReport, lines: &mut Vec<String>) {
    lines.push(format!(
        "Retention preview (dry run, mode: {}, keep-revisions: {})",
        ret.policy.mode.as_str(),
        ret.policy.keep_revisions
    ));
    lines.push(format!(
        "  Protected stash: {} copy(ies), {} / {} cap{}",
        ret.stash_count,
        human_pair(ret.stash_bytes),
        human_pair(ret.policy.stash_cap_bytes),
        if ret.stash_over_cap {
            " (OVER CAP)"
        } else {
            ""
        }
    ));
    lines.push(format!(
        "  Regular pool:    {} copy(ies), {} ({} candidate(s), {} reclaimable)",
        ret.regular_count,
        human_pair(ret.regular_bytes),
        ret.candidate_count,
        human_pair(ret.reclaimable_bytes)
    ));
    lines.push(format!("  Note: {}", sanitize_terminal(&ret.guidance)));
}

fn render_tools_tab(links: &ToolLinksReport, lines: &mut Vec<String>) {
    lines.push(format!(
        "Unlinked models: {}  Unlinked tool sets: {}",
        links.unlinked_models.len(),
        links.unlinked_tool_sets.len()
    ));
    lines.push(format!(
        "Linked model/tool sets: {} (catalog-only; run `tool-links --verify` to hash disk)",
        links.links.len()
    ));
    if links.links.is_empty() {
        lines.push("  No model plans are linked to saved tool archives yet.".into());
        return;
    }
    for link in &links.links {
        lines.push(format!(
            "  -> {}  =>  {}  [model: {}, tools: {}, tested: {}]",
            sanitize_terminal(&link.model.repo_id),
            sanitize_terminal(&link.tools.repo_id),
            link.model.verification,
            link.tools.verification,
            link.tested
        ));
    }
}

/// Run the interactive keyboard-driven read-only terminal session over stdio.
pub fn run_stdio(config_path: &Path, initial_tab: TuiTab) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_session(config_path, initial_tab, stdin.lock(), stdout.lock())
}

#[derive(Debug, PartialEq, Eq)]
enum CmdRead {
    Line(String),
    TooLong,
    Eof,
}

/// Run the interactive TUI loop over arbitrary `BufRead` + `Write` streams.
pub fn run_session<R: BufRead, W: Write>(
    config_path: &Path,
    initial_tab: TuiTab,
    mut reader: R,
    mut writer: W,
) -> Result<()> {
    let mut snap = TuiSnapshot::load(&load_config(config_path)?)?;
    let mut tab = initial_tab;
    let mut filter = String::new();
    let mut show_help = false;
    let mut status_note: Option<String> = None;

    let mut make_room = snap.retention.policy.mode == RetentionMode::MakeRoom;

    loop {
        let mut frame = render_screen(&snap, tab, &filter, show_help);
        if let Some(note) = status_note.take() {
            frame.push('\n');
            frame.push_str("Notice: ");
            frame.push_str(&sanitize_terminal(&note));
        }
        match write!(writer, "{frame}\n> ").and_then(|()| writer.flush()) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            Err(e) => return Err(Error::new("tui_io_failed", e.to_string())),
        }

        let cmd = match read_cmd(&mut reader)? {
            CmdRead::Eof => return Ok(()),
            CmdRead::TooLong => {
                status_note = Some(format!(
                    "Command exceeded {MAX_CMD_BYTES}-byte limit and was ignored."
                ));
                continue;
            }
            CmdRead::Line(line) => line,
        };
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "q" | "quit" | "exit" => return Ok(()),
            "1" | "overview" => {
                tab = TuiTab::Overview;
                show_help = false;
            }
            "2" | "models" => {
                tab = TuiTab::Models;
                show_help = false;
            }
            "3" | "alerts" => {
                tab = TuiTab::Alerts;
                show_help = false;
            }
            "4" | "protected" => {
                tab = TuiTab::Protected;
                show_help = false;
            }
            "5" | "retention" => {
                tab = TuiTab::Retention;
                show_help = false;
            }
            "6" | "tools" => {
                tab = TuiTab::Tools;
                show_help = false;
            }
            "m" | "mode" => {
                let next_make_room = !make_room;
                match load_config(config_path).and_then(|mut cfg| {
                    cfg.inspect_only = true;
                    let mut policy = RetentionPolicy::default_for(&cfg);
                    policy.mode = if next_make_room {
                        RetentionMode::MakeRoom
                    } else {
                        RetentionMode::KeepAll
                    };
                    snap.retention = vault::retention_preview(&cfg, policy)?;
                    Ok(())
                }) {
                    Ok(()) => {
                        make_room = next_make_room;
                        tab = TuiTab::Retention;
                        status_note = Some(format!(
                            "Retention mode set to {}.",
                            if make_room { "make-room" } else { "keep-all" }
                        ));
                    }
                    Err(error) => {
                        status_note = Some(format!(
                            "Mode switch failed ({}): {}.",
                            error.code, error.message
                        ));
                    }
                }
            }
            "r" | "refresh" => {
                match load_config(config_path).and_then(|mut cfg| {
                    let mut next = TuiSnapshot::load(&cfg)?;
                    let target_mode = if make_room {
                        RetentionMode::MakeRoom
                    } else {
                        RetentionMode::KeepAll
                    };
                    if next.retention.policy.mode != target_mode {
                        cfg.inspect_only = true;
                        let mut policy = RetentionPolicy::default_for(&cfg);
                        policy.mode = target_mode;
                        next.retention = vault::retention_preview(&cfg, policy)?;
                    }
                    Ok(next)
                }) {
                    Ok(next) => {
                        snap = next;
                        status_note = Some("Reloaded local catalog state.".into());
                    }
                    Err(error) => {
                        status_note = Some(format!(
                            "Reload failed ({}): {}; showing previous snapshot.",
                            error.code, error.message
                        ));
                    }
                }
            }
            "c" | "clear" => {
                filter.clear();
            }
            "h" | "?" | "help" => {
                show_help = !show_help;
            }
            _ if trimmed.starts_with('/') => {
                filter = trimmed[1..].trim().to_owned();
                tab = TuiTab::Models;
                show_help = false;
            }
            _ => {
                show_help = true;
            }
        }
    }
}

fn load_config(config_path: &Path) -> Result<Config> {
    let text = crate::cli::read_text(config_path)?;
    let parsed = Config::parse(&text)?;
    vault::locate(&parsed, config_path)
}

fn read_cmd<R: BufRead>(reader: &mut R) -> Result<CmdRead> {
    let mut buf = Vec::new();
    let mut saw_any = false;
    let mut oversized = false;
    loop {
        let avail = match reader.fill_buf() {
            Ok(slice) => slice,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::new("tui_io_failed", e.to_string())),
        };
        if avail.is_empty() {
            return Ok(if !saw_any {
                CmdRead::Eof
            } else if oversized {
                CmdRead::TooLong
            } else {
                CmdRead::Line(String::from_utf8_lossy(&buf).into_owned())
            });
        }
        saw_any = true;
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            let content = &avail[..pos];
            if !oversized && buf.len().saturating_add(content.len()) <= MAX_CMD_BYTES {
                buf.extend_from_slice(content);
            } else {
                oversized = true;
            }
            reader.consume(take);
            return Ok(if oversized {
                CmdRead::TooLong
            } else {
                CmdRead::Line(String::from_utf8_lossy(&buf).into_owned())
            });
        }
        let len = avail.len();
        if !oversized && buf.len().saturating_add(len) <= MAX_CMD_BYTES {
            buf.extend_from_slice(avail);
        } else {
            oversized = true;
        }
        reader.consume(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn test_vault_config() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let vol = root.join("vol");
        std::fs::create_dir_all(&vol).unwrap();
        let cfg_path = root.join("modelprepper.toml");
        let mut cfg = Config::default_for(root.join("catalog"), vol);
        cfg.storage.min_free_bytes = 0;
        std::fs::write(&cfg_path, toml::to_string(&cfg).unwrap()).unwrap();
        let located = vault::locate(&cfg, &cfg_path).unwrap();
        vault::initialize(&located).unwrap();

        let src = root.join("src_model");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("weights.bin"), b"abc").unwrap();
        let imp =
            vault::import_baseline(&located, &src, "example/alpha", &"a".repeat(40), "primary")
                .unwrap();
        vault::protect_plan(&located, &imp.plan_id, Some("keep me")).unwrap();
        (dir, cfg_path)
    }

    #[test]
    fn interactive_session_navigates_all_tabs_filters_and_exits_cleanly() {
        let (_dir, cfg_path) = test_vault_config();
        let commands = "MODELS\n/protected\nc\n3\n4\n5\nm\n6\n?\nr\noverview\nQ\n";
        let mut out = Vec::new();
        run_session(&cfg_path, TuiTab::Overview, Cursor::new(commands), &mut out).unwrap();
        let rendered = String::from_utf8(out).unwrap();
        assert!(rendered.contains("mode: keep-all"));
        assert!(rendered.contains("Retention mode set to make-room."));
        assert!(rendered.contains("ModelPrepper Terminal View (read-only, offline)"));
        assert!(rendered.contains("example/alpha"));
        assert!(rendered.contains("[Protected]"));
        assert!(rendered.contains("Open publisher access alerts: 0"));
        assert!(rendered.contains("Explicitly protected revisions: 1"));
        assert!(rendered.contains("Retention preview (dry run"));
        assert!(rendered.contains("Linked model/tool sets: 0"));
        assert!(rendered.contains("Keyboard commands:"));

        assert_eq!(TuiTab::parse("overview").unwrap(), TuiTab::Overview);
        assert_eq!(TuiTab::parse(" 1 ").unwrap(), TuiTab::Overview);
        assert_eq!(TuiTab::parse("MODELS").unwrap(), TuiTab::Models);
        assert_eq!(TuiTab::parse("2").unwrap(), TuiTab::Models);
        assert_eq!(TuiTab::parse("alerts").unwrap(), TuiTab::Alerts);
        assert_eq!(TuiTab::parse("3").unwrap(), TuiTab::Alerts);
        assert_eq!(TuiTab::parse("protected").unwrap(), TuiTab::Protected);
        assert_eq!(TuiTab::parse("4").unwrap(), TuiTab::Protected);
        assert_eq!(TuiTab::parse("retention").unwrap(), TuiTab::Retention);
        assert_eq!(TuiTab::parse("5").unwrap(), TuiTab::Retention);
        assert_eq!(TuiTab::parse("tools").unwrap(), TuiTab::Tools);
        assert_eq!(TuiTab::parse("6").unwrap(), TuiTab::Tools);
        assert!(TuiTab::parse("invalid").is_err());
    }

    #[test]
    fn renders_all_populated_and_empty_branches_and_sanitizes_ansi() {
        let (_dir, cfg_path) = test_vault_config();
        let located = load_config(&cfg_path).unwrap();
        let mut snap = TuiSnapshot::load(&located).unwrap();

        // Models tab: unmatched filter + ANSI escape sanitization in filter.
        let no_match = render_screen(&snap, TuiTab::Models, "no-such-\x1b[31mmodel", false);
        assert!(no_match.contains("(no preserved copies match)"));
        assert!(!no_match.contains('\x1b'));

        // Alerts tab with unknown upstream history AND an open alert.
        snap.alerts.open_count = 1;
        snap.alerts
            .unknown_upstream_history
            .push("example/alpha".into());
        snap.alerts.alerts.push(vault::UpstreamEvent {
            repo_id: "example/alpha".into(),
            requested_revision: "main".into(),
            kind: "repository_unavailable".into(),
            first_seen: "2026-12-15T00:00:00Z".into(),
            last_seen: "2026-12-15T01:00:00Z".into(),
            observations: 3,
            open: true,
            cleared_at: None,
            detail: "HTTP 401".into(),
            local_copies: 1,
            replicas: 0,
            unreplicated_copies: 1,
        });
        let alerts_text = render_screen(&snap, TuiTab::Alerts, "", false);
        assert!(alerts_text.contains("unknown upstream history"));
        assert!(alerts_text.contains("repository_unavailable"));
        assert!(alerts_text.contains("seen 3x"));
        assert!(alerts_text.contains("Optional backup if space allows"));
        snap.alerts.alerts[0].open = false;
        assert!(!render_screen(&snap, TuiTab::Alerts, "", false).contains("Optional backup"));

        // Protected tab: empty reason branch and completely empty list branch.
        snap.protected.protected[0].reason.clear();
        let prot_no_reason = render_screen(&snap, TuiTab::Protected, "", false);
        assert!(prot_no_reason.contains("example/alpha"));
        assert!(!prot_no_reason.contains("reason:"));
        snap.protected.protected.clear();
        let prot_empty = render_screen(&snap, TuiTab::Protected, "", false);
        assert!(prot_empty.contains("None pinned yet."));

        // Retention tab: over-cap branch.
        snap.retention.stash_over_cap = true;
        let ret_text = render_screen(&snap, TuiTab::Retention, "", false);
        assert!(ret_text.contains("(OVER CAP)"));

        // Tools tab: populated link branch + unprotected model branch.
        let tool_src = cfg_path.parent().unwrap().join("src_tools");
        std::fs::create_dir_all(&tool_src).unwrap();
        std::fs::write(tool_src.join("llama-cli"), b"bin").unwrap();
        vault::import_baseline(
            &located,
            &tool_src,
            "example/llama-cpp",
            &"b".repeat(40),
            "primary",
        )
        .unwrap();
        let mut linked_snap = TuiSnapshot::load(&located).unwrap();
        linked_snap.tool_links.links.push(vault::PlanToolLink {
            model: vault::ToolDependency {
                plan_id: "a".repeat(64),
                repo_id: "example/alpha".into(),
                resolved_revision: "a".repeat(40),
                provenance: "local-baseline".into(),
                volume_label: "primary".into(),
                replica_count: 0,
                saved: true,
                verification: "catalog_only",
                verification_detail: None,
            },
            tools: vault::ToolDependency {
                plan_id: "b".repeat(64),
                repo_id: "example/llama-cpp".into(),
                resolved_revision: "b".repeat(40),
                provenance: "local-tools".into(),
                volume_label: "primary".into(),
                replica_count: 0,
                saved: true,
                verification: "catalog_only",
                verification_detail: None,
            },
            note: String::new(),
            tested: "not_tested",
        });
        let tools_text = render_screen(&linked_snap, TuiTab::Tools, "", false);
        assert!(tools_text.contains("example/alpha  =>  example/llama-cpp"));
        // Unprotected model (`example/llama-cpp`) rendered without `[Protected]` badge.
        let unpinned = render_screen(&linked_snap, TuiTab::Models, "example llama", false);
        assert!(unpinned.contains("example/llama-cpp"));
        assert!(!unpinned.contains("[Protected]"));
    }

    struct ChunkedInterruptReader {
        chunks: Vec<io::Result<Vec<u8>>>,
        idx: usize,
        offset: usize,
    }

    impl io::Read for ChunkedInterruptReader {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
    }

    impl BufRead for ChunkedInterruptReader {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            while self.idx < self.chunks.len() {
                match &self.chunks[self.idx] {
                    Ok(bytes) => {
                        if self.offset < bytes.len() {
                            return Ok(&bytes[self.offset..]);
                        }
                        self.idx += 1;
                        self.offset = 0;
                    }
                    Err(e) => {
                        let kind = e.kind();
                        let msg = e.to_string();
                        self.idx += 1;
                        self.offset = 0;
                        return Err(io::Error::new(kind, msg));
                    }
                }
            }
            Ok(&[])
        }

        fn consume(&mut self, amt: usize) {
            self.offset += amt;
        }
    }

    struct FailingWriter(io::ErrorKind);

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(self.0, "injected write error"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn read_cmd_and_session_handle_oversized_eintr_eof_and_pipe_errors() {
        // Oversized line split across chunks must NOT execute truncated prefix ("q").
        let mut reader = ChunkedInterruptReader {
            chunks: vec![
                Err(io::Error::new(io::ErrorKind::Interrupted, "eintr")),
                Ok(b"q".to_vec()),
                Ok(vec![b' '; 300]),
                Ok(b"not-quit\n".to_vec()),
                Ok(b"  \r\n".to_vec()),
                Ok(b"unknown-cmd\n".to_vec()),
                Ok(b"h\n".to_vec()),
                Ok(b"\xff\xfe".to_vec()), // invalid UTF-8 without trailing newline at EOF
            ],
            idx: 0,
            offset: 0,
        };
        assert_eq!(read_cmd(&mut reader).unwrap(), CmdRead::TooLong);
        assert_eq!(read_cmd(&mut reader).unwrap(), CmdRead::Line("  \r".into()));
        assert_eq!(
            read_cmd(&mut reader).unwrap(),
            CmdRead::Line("unknown-cmd".into())
        );
        assert_eq!(read_cmd(&mut reader).unwrap(), CmdRead::Line("h".into()));
        assert!(matches!(read_cmd(&mut reader).unwrap(), CmdRead::Line(_)));
        assert_eq!(read_cmd(&mut reader).unwrap(), CmdRead::Eof);

        // Oversized line ending at EOF without newline.
        let mut eof_oversized = Cursor::new(vec![b'x'; MAX_CMD_BYTES + 10]);
        assert_eq!(read_cmd(&mut eof_oversized).unwrap(), CmdRead::TooLong);

        // Non-EINTR read error maps to tui_io_failed.
        let mut err_reader = ChunkedInterruptReader {
            chunks: vec![Err(io::Error::other("boom"))],
            idx: 0,
            offset: 0,
        };
        assert_eq!(read_cmd(&mut err_reader).unwrap_err().code, "tui_io_failed");

        // Session handles BrokenPipe cleanly, non-BrokenPipe as tui_io_failed,
        // and recovers from oversized commands, empty lines, unknown commands, and EOF.
        let (_dir, cfg_path) = test_vault_config();
        run_session(
            &cfg_path,
            TuiTab::Overview,
            Cursor::new("q\n"),
            FailingWriter(io::ErrorKind::BrokenPipe),
        )
        .unwrap();
        let err = run_session(
            &cfg_path,
            TuiTab::Overview,
            Cursor::new("q\n"),
            FailingWriter(io::ErrorKind::PermissionDenied),
        )
        .unwrap_err();
        assert_eq!(err.code, "tui_io_failed");

        let long_cmd = format!("q{}not-quit\n\nunknown\nh\n", " ".repeat(300));
        let mut out = Vec::new();
        run_session(&cfg_path, TuiTab::Overview, Cursor::new(long_cmd), &mut out).unwrap();
        let rendered = String::from_utf8(out).unwrap();
        assert!(rendered.contains("Notice: Command exceeded 256-byte limit and was ignored."));
        assert!(rendered.contains("Keyboard commands:"));

        // Persisted [retention] mode = make-room loads directly and persists toggles across refresh.
        crate::settings::set(&cfg_path, "retention", "make-room").unwrap();
        let mut mode_out = Vec::new();
        run_session(
            &cfg_path,
            TuiTab::Retention,
            Cursor::new("m\nr\nm\nq\n"),
            &mut mode_out,
        )
        .unwrap();
        let mode_rendered = String::from_utf8(mode_out).unwrap();
        assert!(mode_rendered.contains("mode: make-room"));
        assert!(mode_rendered.contains("Retention mode set to keep-all."));
        assert!(mode_rendered.contains("Reloaded local catalog state."));
        assert!(mode_rendered.contains("Retention mode set to make-room."));

        // Reload error keeps session alive with a sanitized notice.
        let (dir2, cfg_path2) = test_vault_config();
        // Run a reload after deleting config by injecting a reader that removes the file mid-session.
        struct DeleteThenReloadReader {
            path: std::path::PathBuf,
            step: usize,
        }
        impl io::Read for DeleteThenReloadReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Ok(0)
            }
        }
        impl BufRead for DeleteThenReloadReader {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                match self.step {
                    0 => {
                        let _ = std::fs::remove_file(&self.path);
                        Ok(b"r\n")
                    }
                    1 => Ok(b"q\n"),
                    _ => Ok(&[]),
                }
            }
            fn consume(&mut self, amt: usize) {
                if amt > 0 {
                    self.step += 1;
                }
            }
        }
        let mut out2 = Vec::new();
        run_session(
            &cfg_path2,
            TuiTab::Overview,
            DeleteThenReloadReader {
                path: cfg_path2.clone(),
                step: 0,
            },
            &mut out2,
        )
        .unwrap();
        let rendered2 = String::from_utf8(out2).unwrap();
        assert!(rendered2.contains("Reload failed ("));
        drop(dir2);
    }
}
