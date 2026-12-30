//! Plain terminal text. JSON stays on the machine path and is never colored.
use crate::error::Error;
use crate::runtime::RuntimeInventory;
use std::io::{self, Write};
use std::time::{Duration, Instant};

const GREEN: &str = "32";
const YELLOW: &str = "33";
const RED: &str = "31";
const CYAN: &str = "36";

pub fn columns() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|width| (40..=500).contains(width))
        .or_else(|| {
            terminal_size::terminal_size().map(|(width, _)| usize::from(width.0).clamp(40, 500))
        })
        .unwrap_or(80)
}

pub fn human_pair(bytes: u64) -> String {
    format!(
        "{} ({})",
        scaled(bytes, 1000, &["B", "KB", "MB", "GB", "TB"]),
        scaled(bytes, 1024, &["B", "KiB", "MiB", "GiB", "TiB"])
    )
}

fn scaled(bytes: u64, base: u64, units: &[&str]) -> String {
    if bytes < base {
        return format!("{bytes} {}", units[0]);
    }
    let mut value = bytes as f64;
    let mut index = 0;
    let step = base as f64;
    while value >= step && index + 1 < units.len() {
        value /= step;
        index += 1;
    }
    format!("{value:.1} {}", units[index])
}

pub fn short_id(id: &str) -> String {
    let short: String = id.chars().take(8).collect();
    if short.is_empty() {
        "unknown".into()
    } else {
        short
    }
}

fn paint(on: bool, code: &str, text: &str) -> String {
    if on {
        format!("\u{1b}[{code}m{text}\u{1b}[0m")
    } else {
        text.to_owned()
    }
}

fn clip(text: &str, columns: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= columns {
        return text.to_owned();
    }
    if columns < 5 {
        return chars.into_iter().take(columns).collect();
    }
    let keep = columns - 3;
    let left = keep / 2;
    let right = keep - left;
    let mut out: String = chars[..left].iter().collect();
    out.push_str("...");
    out.extend(chars[chars.len() - right..].iter());
    out
}

fn shorten_middle(text: &str, max: usize) -> String {
    clip(text, max)
}

fn display_path(path: &std::path::Path) -> String {
    let raw = path.display().to_string();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        raw
    }
}

fn plural<N: PartialEq + From<u8> + std::fmt::Display>(
    count: N,
    singular: &str,
    plural: &str,
) -> String {
    if count == N::from(1) {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

pub(crate) fn sanitize_terminal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let bidi = matches!(
            ch,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        );
        if ch.is_control() || bidi {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "\\u{{{:x}}}", ch as u32);
        } else {
            out.push(ch);
        }
    }
    out
}

fn verdict(color: bool, columns: usize, code: &str, word: &str, rest: &str) -> String {
    let safe_word = sanitize_terminal(word);
    let safe_rest = sanitize_terminal(rest);
    let plain = clip(&format!("{safe_word}{safe_rest}"), columns);
    match plain.strip_prefix(&safe_word) {
        Some(tail) => format!("{}{tail}", paint(color, code, &safe_word)),
        None => plain,
    }
}

fn next_line(color: bool, columns: usize, command: &str) -> String {
    let safe = sanitize_terminal(command);
    let plain = clip(&format!("next: {safe}"), columns);
    match plain.strip_prefix("next: ") {
        Some(command) => format!("next: {}", paint(color, CYAN, command)),
        None => plain,
    }
}

pub(crate) fn role_word(role: crate::inventory::Role) -> String {
    serde_json::to_value(role)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "other".into())
}

/// Terms files, the code-free tokenizer directory, and excluded repository code,
/// shown apart from the license verdict. Empty for a release with none of them.
fn terms_and_code_lines(
    files: &[crate::inventory::SourceFile],
    uncaptured: &[crate::hub::UncapturedTerms],
    tokenizer_directory: Option<&str>,
    show_code: bool,
    columns: usize,
) -> Vec<String> {
    use crate::inventory::Role;
    let mut lines = Vec::new();
    let terms = files
        .iter()
        .filter(|file| file.role == Role::Policy)
        .map(
            |file| match uncaptured.iter().find(|item| item.path == file.path) {
                Some(item) => format!("{} (text not captured: {})", file.path, item.reason),
                None => file.path.clone(),
            },
        )
        .collect::<Vec<_>>();
    if !terms.is_empty() {
        lines.push(field(
            columns,
            "terms",
            &format!(
                "{}  (publisher terms, kept, not license-matched)",
                terms.join(", ")
            ),
        ));
    }
    if let Some(directory) = tokenizer_directory {
        lines.push(field(
            columns,
            "tokenizer",
            &format!("{directory}/  (code-free; runtimes use this, not the root tokenizer)"),
        ));
    }
    let code = files
        .iter()
        .filter(|file| file.role == Role::RepositoryCode)
        .count();
    if show_code && code > 0 {
        lines.push(field(
            columns,
            "code",
            &format!(
                "{} excluded, untrusted, never run",
                plural(code, "repository code file", "repository code files")
            ),
        ));
    }
    lines
}

fn field(columns: usize, label: &str, value: &str) -> String {
    let safe_label = sanitize_terminal(label);
    let safe_value = sanitize_terminal(value);
    let prefix = format!("  {safe_label}  ");
    let room = columns.saturating_sub(prefix.chars().count()).max(1);
    clip(
        &format!("{prefix}{}", shorten_middle(&safe_value, room)),
        columns,
    )
}

pub fn setup_error_text(error: &Error, color: bool, columns: usize) -> String {
    let advice = match error.code {
        "insufficient_space" => {
            "Check free space. Change --budget, --reserve or --root and preview again."
        }
        "invalid_size" | "budget_required" => {
            "Preview with modelprepper setup --budget 10GB. Choose your own limit."
        }
        "overlapping_vault_paths" => "Choose a --config file outside the --root folder.",
        "config_exists" => {
            "Use modelprepper status for an existing vault or choose a new --config."
        }
        "invalid_setup_root" | "missing_parent" | "directory_not_empty" => {
            "Choose a new --root under an existing folder on the mounted disk."
        }
        _ => return error_text(error, color, columns),
    };
    let mut lines = wrap_words(
        &format!("error: {}", sanitize_terminal(&friendly(error))),
        columns,
    );
    lines.extend(wrap_words(&format!("next: {advice}"), columns));
    lines.join("\n")
}

pub fn error_text(error: &Error, color: bool, columns: usize) -> String {
    let safe = sanitize_terminal(&friendly(error));
    let headline = clip(&format!("error: {safe}"), columns);
    let first = match headline.strip_prefix("error") {
        Some(rest) => format!("{}{rest}", paint(color, RED, "error")),
        None => headline,
    };
    format!("{first}\n{}", next_line(color, columns, &next_for(error)))
}

pub fn clap_text(message: &str, color: bool, columns: usize) -> String {
    let line = message
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("invalid arguments");
    let line = sanitize_terminal(line.trim().trim_start_matches("error:").trim());
    let headline = clip(&format!("error: {line}"), columns);
    let first = match headline.strip_prefix("error") {
        Some(rest) => format!("{}{rest}", paint(color, RED, "error")),
        None => headline,
    };
    format!(
        "{first}\n{}",
        next_line(color, columns, "modelprepper --help")
    )
}

fn reported_path(message: &str) -> &str {
    // The separator is ": " after the path. A drive letter has no space after
    // its colon, so the first colon is not the end of a Windows path.
    message
        .rsplit_once(": ")
        .map(|(path, _)| path)
        .unwrap_or(message)
        .trim()
}

fn friendly(error: &Error) -> String {
    if error.code == "input_read_failed" && is_missing(&error.message) {
        let path = reported_path(&error.message);
        return format!("cannot read {path} (file not found)");
    }
    error
        .message
        .split(" (os error")
        .next()
        .unwrap_or(error.message.as_str())
        .trim()
        .to_owned()
}

fn is_missing(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("os error 2")
        || lower.contains("not found")
        || lower.contains("no such file")
        || lower.contains("cannot find the file")
}

fn next_for(error: &Error) -> String {
    match error.code {
        "input_read_failed" if is_missing(&error.message) => {
            let path = reported_path(&error.message);
            if path.is_empty() || path.to_ascii_lowercase().ends_with(".toml") {
                let target = if path.is_empty() { "config.toml" } else { path };
                format!(
                    "modelprepper config init --output {target} --catalog <dir> --volume <dir>"
                )
            } else {
                "check the file path and retry".into()
            }
        }
        "config_write_failed" => {
            "modelprepper config init --output <new-file> --catalog <dir> --volume <dir>".into()
        }
        "overlapping_vault_paths" => {
            "choose a catalog directory and a volume directory that do not overlap".into()
        }
        "invalid_config" => "modelprepper config check --config <file>".into(),
        "invalid_recipe" | "unsupported_profile" => {
            "use a publisher-safetensors-text-v1 recipe; named and remote artifacts are not retained packages".into()
        }
        "unsupported_source" => {
            "use a supported public Hugging Face model source or retained local artifact".into()
        }
        "unsupported_schema" => {
            "check the file schema_version against the command documentation".into()
        }
        "invalid_usage" => "modelprepper --help".into(),
        "invalid_budget" => "modelprepper budget --config <file> --request <file>".into(),
        "invalid_kit" => "modelprepper kit --config <file> --kit <file>".into(),
        "invalid_collection" => "modelprepper collection preview --file <file>".into(),
        "invalid_selection" => {
            "modelprepper collection select --config <file> --name <name> --file <file>".into()
        }
        "invalid_discovery" => "modelprepper discover --file <file>".into(),
        "invalid_plan" | "plan_not_stored" => {
            "modelprepper status --config <file> or proposals list --config <file>".into()
        }
        "output_exists" => "choose a new output path".into(),
        "export_failed" => "choose a writable directory and a new output path".into(),
        "collection_not_stored" => {
            "modelprepper collection store --config <file> --file <file>".into()
        }
        "vault_not_initialized" => "modelprepper init --config <file>".into(),
        "license_needs_review" => "review the license text, then propose the commit again".into(),
        "proposal_not_approved" => {
            "modelprepper decide --config <file> --plan <id> --decision approve".into()
        }
        "invalid_proposal" => "modelprepper proposals list --config <file>".into(),
        "volume_unavailable" | "volume_identity_mismatch" | "filesystem_unreadable" => {
            "modelprepper status --config <file>".into()
        }
        "filesystem_read_only" => "remount the volume read-write, then retry the command".into(),
        "unsupported_filesystem" => {
            "choose ext4, APFS, NTFS, or another local filesystem this build names".into()
        }
        "unsupported_catalog_filesystem" => {
            "keep the catalog on a local disk; a network share can hold payload only".into()
        }
        "unsupported_staging_filesystem" => {
            "put the checkpoint directory on a local disk, not a network share".into()
        }
        "schedule_preview_mismatch" => {
            "modelprepper schedule preview".into()
        }
        "schedule_install_failed" => {
            "check the host scheduler status, then rerun schedule preview".into()
        }
        "schedule_remove_failed" => "modelprepper schedule remove".into(),
        "schedule_not_installed" => {
            "run modelprepper schedule preview and schedule install first".into()
        }
        "schedule_pause_failed" | "schedule_resume_failed" | "schedule_status_failed" => {
            "inspect the host scheduler directly, then retry modelprepper schedule status".into()
        }
        "schedule_unreadable" => {
            "pass absolute paths; the config file and its parent must be readable".into()
        }
        "vault_not_ready" => "modelprepper init --config <file>".into(),
        "repository_not_found_or_private" => {
            "check the repository id; private and missing repos look the same".into()
        }
        "revision_not_found" => {
            "modelprepper resolve --repo <org/model> --revision <commit>".into()
        }
        "path_not_found" | "unsafe_path" => {
            "pass a real directory, not a file, symlink, or missing path".into()
        }
        "evidence_mismatch" => "restore the reviewed license file, then run adopt again".into(),
        "destination_conflict" => "modelprepper status --config <file>".into(),
        "source_remove_failed" => {
            "the preserved copy was kept; inspect the source file named above".into()
        }
        "storage_ceiling_reached" | "insufficient_space" => {
            "free space or adjust storage limits in config, then run status --config <file>".into()
        }
        "period_budget_exhausted" => {
            "wait for the next UTC week or adjust transfer.max_transfer_bytes_per_period".into()
        }
        "grant_dropped" | "grant_not_recorded" => {
            "modelprepper decide --config <file> --plan <id> --decision approve".into()
        }
        "grant_blocked" => "modelprepper proposals show --config <file> --plan <id>".into(),
        "config_not_found" => {
            "modelprepper setup or config init".into()
        }
        "unknown_setting" | "invalid_size" => "modelprepper settings".into(),
        "already_preserved" => "modelprepper status --config <file>".into(),
        "revision_outside_bounds" => {
            "a selected file is larger than one ranged download allows; this revision cannot be fetched".into()
        }
        "directory_not_empty" => {
            "choose an empty volume directory, then use adopt or import for existing models".into()
        }
        "volume_configuration_changed" | "volume_identity_missing" => {
            "restore the original disk or config path, then run status --config <file>".into()
        }
        "unsafe_vault_path" => {
            "use a real directory path without dot segments, symlinks, or reparse points".into()
        }
        "proposal_not_found" => {
            "pass the full 64-character plan id from proposals list --config <file>".into()
        }
        "stale_policy" => "policy changed; run propose again to record a current review".into(),
        "decision_conflict" => {
            "a rejected review cannot be approved; propose the source again".into()
        }
        "access_restricted" => "only public ungated repositories are supported".into(),
        "replica_same_volume" | "unknown_volume" => {
            "choose a different configured volume label from status --config <file>".into()
        }
        "not_sealed" | "revision_not_sealed" => {
            "check for modelprepper-bundle.json and run status --config <file>".into()
        }
        "unsupported_catalog_schema" => {
            "upgrade ModelPrepper or restore a compatible catalog backup".into()
        }
        "selection_changed" | "hash_mismatch" | "size_mismatch" => {
            "restore or re-verify the source files with verify-local before retrying".into()
        }
        "invalid_repo" | "invalid_revision" | "empty_revision" => {
            "check the repository id (owner/model) and revision, then retry".into()
        }
        "source_unavailable" | "source_status" | "source_read_failed" => {
            "check network connectivity and retry the publisher request".into()
        }
        "release_rate_limited" => "wait for the GitHub rate limit to reset before checking again".into(),
        "release_not_found"
        | "release_unavailable"
        | "release_asset_unavailable"
        | "invalid_version"
        | "unsupported_platform" => {
            "check published tags at GitHub Releases or build from source".into()
        }
        "proposal_rejected" => "modelprepper propose --config <file> --repo <org/model>".into(),
        "writer_busy" => "wait for the other ModelPrepper process to finish, then retry".into(),
        "confirmation_required" => "rerun in a terminal or pass --yes".into(),
        "no_stable_release" | "prerelease_rejected" => {
            "build from source or pass --version <tag> for an explicit published release".into()
        }
        "checksum_mismatch"
        | "checksums_invalid"
        | "checksums_unavailable"
        | "archive_invalid"
        | "archive_too_large"
        | "version_mismatch" => "modelprepper update --check".into(),
        "symlink_rejected" => {
            "install into a real local directory without symlink or reparse-point ancestors".into()
        }
        "untrusted_url" | "unexpected_encoding" | "invalid_redirect" | "redirect_limit" => {
            "check network proxies and retry against official HTTPS endpoints".into()
        }
        "unsupported_policy" => {
            "review supported licenses, profiles, and approval modes in config".into()
        }
        "invalid_output" => {
            "choose a new snapshot path outside the catalog and managed volumes".into()
        }
        "replica_not_recorded" => {
            "create a replica first with modelprepper replica --config <file> --plan <id> --volume <label>".into()
        }
        "invalid_inventory" => "inspect the inventory JSON fields and hashes, then retry".into(),
        "input_too_large" | "invalid_encoding" => {
            "keep metadata files UTF-8 and within the 2 MiB limit".into()
        }
        "invalid_range" | "invalid_checkpoint" => {
            "inspect the pinned identity and staging directory before retrying".into()
        }
        "missing_evidence_digest" => {
            "record a version 2 observation with evidence_sha256 before passing --evidence-log".into()
        }
        "unsafe_staging_path" | "staging_directory_not_owned" => {
            "choose a clean absolute local staging directory outside the catalog and volumes".into()
        }
        "same_plan_id" | "not_model_bundle" | "not_tool_bundle" => {
            "pass a preserved model plan id to --plan and a kept tool set plan id to --tools".into()
        }
        "tool_plan_not_stored" => {
            "save the tool folder first with modelprepper keep-tools, then link its plan id".into()
        }
        "invalid_tool_link_note" => {
            "keep --note within 200 characters without control characters".into()
        }
        "tool_link_not_found" => "modelprepper tool-links --config <file>".into(),
        "invalid_tool_name" => {
            "use a short tool set name with letters, numbers, dots, underscores or hyphens".into()
        }
        "unsafe_tool_source" => {
            "pass a dedicated local folder outside the vault and downloads directories".into()
        }
        "tool_preview_changed" => "rerun the tool preview command before confirming".into(),
        "invalid_restore_parent" => {
            "choose an existing absolute folder outside the vault and downloads folders".into()
        }
        "tool_restore_incomplete" => {
            "inspect the partial folder, leave it in place, and preview restore-tools with another parent".into()
        }
        "invalid_frequency" => {
            "choose hourly, 6h, daily or weekly for check-frequency".into()
        }
        "plan_not_protected" => "modelprepper protected --config <file>".into(),
        "invalid_protection_reason" => {
            "keep --reason within 200 characters without control characters".into()
        }
        "invalid_snapshot" => {
            "choose a valid standalone catalog snapshot file created by catalog-backup".into()
        }
        _ => "modelprepper --help".into(),
    }
}

pub(crate) fn render_safetensors_inspection(
    r: &crate::vault::SafetensorsInspection,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            CYAN,
            r.status,
            "  Static offline inspection only (no hashes, no execution)",
        ),
        field(columns, "bundle", &r.bundle_id[..r.bundle_id.len().min(12)]),
        field(columns, "selected", &r.selected.to_string()),
        field(columns, "skipped", &r.skipped.to_string()),
        field(columns, "reason", r.reason),
    ];
    for file in &r.files {
        lines.push(format!(
            "  {}  {} ({}, tensors={})",
            file.status, file.path, file.reason, file.tensor_count
        ));
    }
    for finding in &r.template_findings {
        lines.push(format!(
            "  [{}] {} {}: {}",
            finding.severity, finding.path, finding.code, finding.detail
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_scrub(r: &crate::vault::ScrubReport, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            if r.ok && r.deferred_copies == 0 && r.skipped_offline == 0 {
                GREEN
            } else {
                YELLOW
            },
            r.status,
            "  Offline fixity check (damaged files are kept)",
        ),
        field(columns, "checked", &r.checked_copies.to_string()),
        field(columns, "verified", &r.verified_copies.to_string()),
        field(columns, "damaged", &r.damaged_copies.to_string()),
        field(columns, "skipped offline", &r.skipped_offline.to_string()),
        field(columns, "deferred", &r.deferred_copies.to_string()),
        field(columns, "bytes charged", &human_pair(r.bytes_charged)),
        field(columns, "bytes verified", &human_pair(r.bytes_verified)),
        field(
            columns,
            "budget reached",
            if r.budget_reached { "yes" } else { "no" },
        ),
    ];
    for entry in &r.entries {
        lines.push(format!(
            "  {}  {} {} {} ({})",
            entry.status,
            entry.copy_kind,
            entry.volume_label,
            &entry.plan_id[..entry.plan_id.len().min(12)],
            entry.detail
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_repair(r: &crate::vault::RepairReport, columns: usize) -> String {
    let mut lines = vec![
        verdict(false, columns, GREEN, r.status, "  Offline bundle repair"),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "direction", r.direction),
        field(
            columns,
            "route",
            &format!("{} -> {}", r.source_volume, r.target_volume),
        ),
        field(
            columns,
            "repaired files",
            &r.repaired_files.len().to_string(),
        ),
        field(columns, "verified bytes", &human_pair(r.verified_bytes)),
    ];
    for name in &r.repaired_files {
        lines.push(format!("  repaired  {name}"));
    }
    lines.join("\n")
}

pub(crate) fn render_keygen(r: &crate::vault::KeygenReport, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  Owner signing key created",
        ),
        field(columns, "algorithm", r.algorithm),
        field(columns, "key id", &r.key_id),
        field(columns, "path", &r.key_path.display().to_string()),
        field(columns, "public key", &r.public_key_hex),
    ];
    if let Some(sec) = &r.secondary_public_key_hex {
        lines.push(field(columns, "secondary key", sec));
    }
    lines.join("\n")
}

pub(crate) fn render_bundle_sign(
    r: &crate::vault::BundleSignatureReport,
    columns: usize,
) -> String {
    [
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  Bundle manifest signed with owner key",
        ),
        field(columns, "algorithm", r.algorithm),
        field(columns, "key id", &r.key_id),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "bundle sha256", &r.bundle_sha256),
        field(columns, "renewed from", &r.renewed_from_count.to_string()),
        field(
            columns,
            "signature",
            &r.signature_path.display().to_string(),
        ),
    ]
    .join("\n")
}

pub(crate) fn render_bundle_verify_sig(
    r: &crate::vault::BundleSignatureVerifyReport,
    columns: usize,
) -> String {
    [
        verdict(
            false,
            columns,
            if r.ok { GREEN } else { YELLOW },
            r.status,
            "  Offline owner bundle signature check",
        ),
        field(columns, "algorithm", &r.algorithm),
        field(columns, "key id", &r.key_id),
        field(
            columns,
            "post-quantum",
            if r.post_quantum_verified {
                "yes"
            } else {
                "no (classical only)"
            },
        ),
        field(columns, "policy", r.policy),
        field(
            columns,
            "history",
            &format!(
                "{}/{} verified",
                r.historical_verified_count, r.historical_count
            ),
        ),
        field(
            columns,
            "bundle id",
            &r.bundle_id[..r.bundle_id.len().min(12)],
        ),
        field(columns, "bundle sha256", &r.bundle_sha256),
        field(columns, "license verified", "no"),
    ]
    .join("\n")
}

pub(crate) fn render_oms_inspection(
    r: &crate::vault::OmsInspectionReport,
    columns: usize,
) -> String {
    [
        verdict(
            false,
            columns,
            CYAN,
            r.status,
            "  Offline OMS envelope inspection",
        ),
        field(columns, "envelope kind", r.envelope_kind),
        field(
            columns,
            "crypto verified",
            if r.cryptographically_verified {
                "yes"
            } else {
                "no (TUF root not checked)"
            },
        ),
        field(columns, "note", r.note),
    ]
    .join("\n")
}

pub(crate) fn render_drill_sign(r: &crate::readiness::DrillSignReport, columns: usize) -> String {
    [
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  Readiness drill receipt signed",
        ),
        field(columns, "algorithm", r.algorithm),
        field(columns, "key id", &r.key_id),
        field(columns, "prior sigs", &r.prior_signature_count.to_string()),
        field(columns, "recipe digest", &r.recipe_digest),
        field(columns, "output", &r.output_path.display().to_string()),
    ]
    .join("\n")
}

pub(crate) fn render_view_export(r: &crate::vault::ViewExport, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  Read-only runtime view exported (custody unchanged)",
        ),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "output", &r.output_dir.display().to_string()),
        field(columns, "files", &r.file_count.to_string()),
        field(columns, "logical bytes", &human_pair(r.logical_bytes)),
        field(columns, "offline task", r.offline_task),
    ];
    if let Some(alloc) = r.allocated_bytes {
        lines.push(field(columns, "allocated on disk", &human_pair(alloc)));
    }
    lines.join("\n")
}

pub(crate) fn render_capability_packs(
    r: &crate::fit::CapabilityPackReport,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            CYAN,
            r.status,
            "  Dated hardware-tiered capability packs (manual review required)",
        ),
        field(columns, "dated", r.dated),
        field(columns, "route", r.network_route),
        field(
            columns,
            "matched tier",
            r.recommended_pack_id.unwrap_or("unknown"),
        ),
    ];
    for p in &r.packs {
        let marker = if p.recommended_for_hardware { "*" } else { " " };
        lines.push(format!(
            "  {marker} {}  {}  (disk={}, ram={}, models={})",
            p.id,
            p.label,
            p.disk_fit,
            p.memory_fit,
            p.models.join(", ")
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_runtime_release_preview(
    r: &crate::runtime_release::RuntimeReleasePreview,
    columns: usize,
) -> String {
    [
        verdict(
            false,
            columns,
            CYAN,
            r.status,
            "  Offline pinned runtime release preview",
        ),
        field(columns, "repo", &r.repo),
        field(columns, "tag", &r.tag),
        field(columns, "api url", &r.api_url),
    ]
    .join("\n")
}

pub(crate) fn render_runtime_release(
    r: &crate::runtime_release::RuntimeReleaseReport,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            CYAN,
            r.status,
            "  Pinned runtime release metadata (no assets downloaded)",
        ),
        field(columns, "repo", &r.repo),
        field(columns, "tag", &r.tag_name),
        field(columns, "assets", &r.assets.len().to_string()),
        field(columns, "host matches", &r.matching_assets.to_string()),
    ];
    for asset in &r.assets {
        let mark = if asset.matches_host_platform {
            "*"
        } else {
            " "
        };
        lines.push(format!(
            "  {mark} {} ({}, sha256={})",
            asset.name,
            human_pair(asset.size_bytes),
            asset.sha256.as_deref().unwrap_or("absent")
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_parity_create(r: &crate::vault::ParityCreateReport, columns: usize) -> String {
    [
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  Reed-Solomon parity sidecar created",
        ),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "volume", &r.volume_label),
        field(
            columns,
            "geometry",
            &format!(
                "k={} m={} ({} byte shards, {} stripes)",
                r.data_shards_per_stripe, r.parity_shards_per_stripe, r.shard_bytes, r.stripes
            ),
        ),
        field(columns, "payload", &human_pair(r.payload_bytes)),
        field(columns, "sidecar", &human_pair(r.sidecar_bytes)),
    ]
    .join("\n")
}

pub(crate) fn render_parity_report(r: &crate::vault::ParityReport, columns: usize) -> String {
    [
        verdict(
            false,
            columns,
            if r.ok { GREEN } else { YELLOW },
            r.status,
            "  Offline Reed-Solomon parity check",
        ),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "volume", &r.volume_label),
        field(columns, "stripes checked", &r.stripes_checked.to_string()),
        field(columns, "damaged shards", &r.damaged_shards.to_string()),
        field(
            columns,
            "recoverable stripes",
            &r.recoverable_stripes.to_string(),
        ),
        field(
            columns,
            "unrecoverable stripes",
            &r.unrecoverable_stripes.to_string(),
        ),
    ]
    .join("\n")
}

pub(crate) fn render_parity_repair(r: &crate::vault::ParityRepairReport, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  Offline Reed-Solomon parity repair",
        ),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "volume", &r.volume_label),
        field(columns, "repaired shards", &r.repaired_shards.to_string()),
        field(
            columns,
            "repaired files",
            &r.repaired_files.len().to_string(),
        ),
        field(columns, "verified bytes", &human_pair(r.verified_bytes)),
    ];
    for name in &r.repaired_files {
        lines.push(format!("  repaired  {name}"));
    }
    lines.join("\n")
}

pub(crate) fn render_bagit_export(r: &crate::vault::BagItExport, columns: usize) -> String {
    [
        verdict(
            false,
            columns,
            GREEN,
            r.status,
            "  RFC 8493 BagIt v1.0 export (vault unchanged)",
        ),
        field(columns, "plan", &r.plan_id[..r.plan_id.len().min(12)]),
        field(columns, "repo", &r.repo_id),
        field(columns, "revision", &r.resolved_revision),
        field(columns, "output", &r.output_dir.display().to_string()),
        field(columns, "files", &r.payload_files.to_string()),
        field(columns, "payload", &human_pair(r.payload_bytes)),
    ]
    .join("\n")
}

pub(crate) fn render_bagit_verification(
    r: &crate::vault::BagItVerification,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            if r.ok { GREEN } else { YELLOW },
            r.status,
            "  Offline RFC 8493 BagIt v1.0 verification (vault unchanged)",
        ),
        field(columns, "bag", &r.bag_dir.display().to_string()),
        field(columns, "files", &r.payload_files.to_string()),
        field(columns, "payload", &human_pair(r.payload_bytes)),
        field(
            columns,
            "oxum matched",
            if r.oxum_matched { "yes" } else { "absent" },
        ),
        field(columns, "upstream provenance", "not established"),
    ];
    if let Some(repo) = &r.repo_id {
        lines.push(field(columns, "repo", repo));
    }
    if let Some(rev) = &r.resolved_revision {
        lines.push(field(columns, "revision", rev));
    }
    lines.join("\n")
}

pub(crate) fn render_vault_diff(r: &crate::vault::VaultDiff, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            CYAN,
            r.status,
            "  Offline snapshot comparison",
        ),
        field(columns, "in both", &r.in_both.to_string()),
        field(columns, "only left", &r.only_in_left.len().to_string()),
        field(columns, "only right", &r.only_in_right.len().to_string()),
        field(
            columns,
            "provenance diffs",
            &r.provenance_differences.len().to_string(),
        ),
    ];
    for item in &r.only_in_left {
        lines.push(format!(
            "  - {} {} ({})",
            item.repo_id,
            &item.resolved_revision[..item.resolved_revision.len().min(12)],
            item.volume_label
        ));
    }
    for item in &r.only_in_right {
        lines.push(format!(
            "  + {} {} ({})",
            item.repo_id,
            &item.resolved_revision[..item.resolved_revision.len().min(12)],
            item.volume_label
        ));
    }
    for diff in &r.provenance_differences {
        lines.push(format!(
            "  ~ {} left={} right={}",
            &diff.plan_id[..diff.plan_id.len().min(12)],
            diff.left_provenance,
            diff.right_provenance
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_cluster(r: &crate::vault::ClusterReport, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            false,
            columns,
            if r.entries_with_gaps == 0 {
                GREEN
            } else {
                CYAN
            },
            if r.total_originals == 0 {
                "empty"
            } else if r.entries_with_gaps == 0 {
                "complete"
            } else {
                "gaps_found"
            },
            "  Offline capability-cluster summary",
        ),
        field(columns, "originals", &r.total_originals.to_string()),
        field(columns, "complete stacks", &r.complete_stacks.to_string()),
        field(
            columns,
            "entries with gaps",
            &r.entries_with_gaps.to_string(),
        ),
    ];
    for e in &r.entries {
        let state = if e.stack_complete {
            "complete".to_owned()
        } else {
            format!("gaps: {}", e.gaps.join(", "))
        };
        lines.push(format!(
            "  {}  {}  (replicas={}, tools={}, verify={})  {}",
            &e.plan_id[..e.plan_id.len().min(12)],
            e.repo_id,
            e.replica_count,
            e.tool_link_count,
            e.verification_status,
            state
        ));
    }
    lines.join("\n")
}

pub fn render_brief(r: &crate::vault::Brief, color: bool, columns: usize) -> String {
    let free = r
        .default_free_bytes
        .map(human_pair)
        .unwrap_or_else(|| "unknown".into());
    [
        verdict(color, columns, CYAN, "brief", "  Local records only"),
        field(columns, "originals", &r.recorded_originals.to_string()),
        field(columns, "watches", &r.configured_watches.to_string()),
        field(columns, "undecided", &r.pending_reviews.to_string()),
        field(columns, "open alerts", &r.open_alerts.to_string()),
        field(
            columns,
            "last open",
            r.latest_open_observation_utc.as_deref().unwrap_or("none"),
        ),
        field(columns, "history gaps", &r.history_gaps.to_string()),
        field(
            columns,
            "single copy",
            &r.originals_without_backup.to_string(),
        ),
        field(
            columns,
            "unverified copies",
            &r.unverified_copies.to_string(),
        ),
        field(columns, "damaged copies", &r.damaged_copies.to_string()),
        field(
            columns,
            "unavailable",
            &format!("{} disk(s)", r.unavailable_volumes),
        ),
        field(columns, "default disk", &r.default_disk.replace('_', " ")),
        field(columns, "free", &free),
        field(columns, "reserve", &human_pair(r.reserve_bytes)),
        field(columns, "next", r.next),
    ]
    .join("\n")
}

pub(crate) fn render_explanation(
    r: &crate::ollama::Explanation,
    color: bool,
    columns: usize,
) -> String {
    let mut lines = vec![render_brief(&r.brief, color, columns), String::new()];
    lines.extend(wrap_words(
        &format!("Ollama {} on {}", r.model, r.endpoint),
        columns,
    ));
    if let Some(reason) = r.failure {
        lines.extend(wrap_words(reason, columns));
    } else if let Some(text) = &r.summary_untrusted {
        lines.extend(wrap_words(
            "Untrusted explanation. Check the local report above.",
            columns,
        ));
        lines.extend(
            wrap_words(text, columns.saturating_sub(2))
                .iter()
                .map(|s| format!("> {s}")),
        );
    } else {
        lines.extend(wrap_words(
            "Offline preview. Only the following vault fields go into the prompt.",
            columns,
        ));
        if let Some(facts) = r.request["messages"][1]["content"].as_str() {
            lines.extend(wrap_words(&facts.replace(',', ", "), columns));
        }
        lines.extend(wrap_words("Use --json to inspect the request. Add --send-local to send current values once. The server can log them.",columns));
    }
    lines.join("\n")
}

pub fn render_alerts(report: &crate::vault::Alerts, color: bool, columns: usize) -> String {
    let mut lines = vec![verdict(
        color,
        columns,
        if report.open_count > 0 { YELLOW } else { CYAN },
        "alerts",
        &format!("  {} open (local records)", report.open_count),
    )];
    for event in &report.alerts {
        lines.push(format!(
            "  {} @ {}",
            sanitize_terminal(&event.repo_id),
            sanitize_terminal(&event.requested_revision)
        ));
        lines.push(field(columns, "access", upstream_words(&event.kind)));
        lines.push(field(
            columns,
            "last seen",
            &sanitize_terminal(&event.last_seen),
        ));
        lines.push(format!("  {}", protected_words(event)));
    }
    for repo in &report.unknown_upstream_history {
        lines.push(format!(
            "  Incomplete history after recovery: {}",
            sanitize_terminal(repo)
        ));
    }
    if report
        .alerts
        .iter()
        .any(crate::vault::UpstreamEvent::suggest_backup)
    {
        lines.push(field(
            columns,
            "optional backup",
            "If space allows, check modelprepper replica-budget.",
        ));
    }
    lines.push("  No publisher contacted. Verify copies on disk separately.".into());
    lines.join("\n")
}

pub fn render_overview(report: &crate::vault::Overview, color: bool, columns: usize) -> String {
    let s = &report.summary;
    let base = render_status(report, color, columns);
    let (heading, body) = base.split_once('\n').unwrap_or((&base, ""));
    let size = s
        .recorded_bytes
        .map_or_else(|| "unknown".into(), crate::settings::finite_size);
    [
        heading.to_owned(),
        field(
            columns,
            "catalog",
            &format!(
                "{} originals, {} optional backups, {} without a backup",
                s.originals, s.backup_copies, s.originals_without_backup
            ),
        ),
        field(
            columns,
            "quota",
            &format!(
                "{}  {size} of {}",
                sanitize_terminal(&s.default_volume),
                crate::settings::finite_size(s.storage_limit_bytes)
            ),
        ),
        field(
            columns,
            "checks",
            &format!(
                "{} configured, {} watched, timer not checked",
                s.check_frequency, s.watch_count
            ),
        ),
        field(
            columns,
            "downloads",
            &if s.download_window_utc == "always" {
                "any time".to_string()
            } else {
                format!("{} UTC", s.download_window_utc)
            },
        ),
        field(columns, "source alerts", &format!("{} open", s.open_alerts)),
        body.to_owned(),
    ]
    .join("\n")
}

pub fn render_status(status: &crate::vault::Status, color: bool, columns: usize) -> String {
    let has_mismatch = status
        .volumes
        .iter()
        .any(|volume| volume.state == "identity_mismatch");
    let has_attention = status
        .volumes
        .iter()
        .any(|volume| volume.state != "mounted" || volume.read_only);
    let (code, word) = if has_mismatch {
        (RED, "mismatch")
    } else if status.state != "ready" {
        (YELLOW, "blocked")
    } else if has_attention {
        (YELLOW, "attention")
    } else {
        (GREEN, "ready")
    };
    let mut lines = vec![verdict(
        color,
        columns,
        code,
        word,
        &format!("  vault {}", short_id(&status.vault_id)),
    )];
    lines.push(field(columns, "network route", status.network_route));
    let reads = &status.payload_reads;
    if reads.body_bytes > 0 || reads.unfinished_attempts > 0 {
        lines.push(field(
            columns,
            "payload read",
            &format!(
                "{} including retries (catalog)",
                human_pair(reads.body_bytes)
            ),
        ));
    }
    if reads.unfinished_attempts > 0 {
        lines.push(field(
            columns,
            "incomplete",
            &format!("{} unfinished attempts excluded", reads.unfinished_attempts),
        ));
    }
    for volume in &status.volumes {
        let space = match volume.available_bytes {
            Some(bytes) => format!("{} free", human_pair(bytes)),
            None => "space not measured".into(),
        };
        // The path is clipped on its own line. Putting it beside the state
        // let a long Windows path swallow "mounted" inside the ellipsis.
        let kind = if volume.filesystem == "unmeasured" {
            String::new()
        } else if volume.read_only {
            format!("  {} read-only", volume.filesystem)
        } else {
            format!("  {}", volume.filesystem)
        };
        let head = format!("  {}  {}{kind}", volume.label, volume.state);
        if head.chars().count() + 2 + space.chars().count() <= columns {
            lines.push(format!("{head}  {space}"));
        } else {
            lines.push(clip(&head, columns));
            lines.push(clip(&format!("  {space}"), columns));
        }
        lines.push(field(columns, "path", &display_path(&volume.path)));
        if volume.state != "mounted" {
            lines.extend(wrap_words("Reconnect the original disk at this path or drive letter. Do not initialize a replacement here.",columns));
        }
    }
    if status.preserved.is_empty() {
        lines.push("  preserved  none yet".into());
    } else {
        for copy in &status.preserved {
            lines.push(field(
                columns,
                "preserved",
                &format!(
                    "{} @ {}  {}  {}",
                    copy.repo_id,
                    short_id(&copy.resolved_revision),
                    copy.volume_label,
                    short_id(&copy.plan_id)
                ),
            ));
        }
    }
    for copy in &status.replicas {
        lines.push(field(
            columns,
            "replica",
            &format!(
                "{} @ {}  {}",
                copy.repo_id,
                short_id(&copy.resolved_revision),
                copy.volume_label
            ),
        ));
    }
    for repo in &status.unknown_upstream_history {
        lines.push(field(
            columns,
            "history",
            &format!("unknown after recovery  {repo}  keep copies"),
        ));
    }
    for event in &status.upstream {
        let state = if event.open {
            format!(
                "{} since {}",
                upstream_words(&event.kind),
                day(&event.first_seen)
            )
        } else {
            format!(
                "served again {}",
                day(event.cleared_at.as_deref().unwrap_or_default())
            )
        };
        lines.push(field(
            columns,
            "upstream",
            &crate::runtime::terminal_field(&format!(
                "{} @ {}  {state}",
                event.repo_id,
                revision_label(&event.requested_revision)
            )),
        ));
        lines.push(field(
            columns,
            "seen",
            &format!(
                "last {}, {}",
                day(&event.last_seen),
                plural(event.observations, "observation", "observations")
            ),
        ));
        lines.push(field(columns, "protected", &protected_words(event)));
    }
    let unreplicated = status
        .upstream
        .iter()
        .any(crate::vault::UpstreamEvent::suggest_backup);
    let command = if status
        .volumes
        .iter()
        .any(|volume| volume.state != "mounted")
    {
        "reconnect the disk, then modelprepper status --config <file>"
    } else if unreplicated {
        lines.push(field(
            columns,
            "optional backup",
            "If space allows, copy affected models to another disk.",
        ));
        lines.push(field(
            columns,
            "after sizing",
            "modelprepper replica --config <file> --plan <id> --volume <label>",
        ));
        "modelprepper replica-budget --config <file> --available-bytes <bytes>"
    } else if status.preserved.is_empty() {
        "modelprepper add <org/model>"
    } else {
        "modelprepper local list --config <file>"
    };
    lines.push(next_line(color, columns, command));
    lines.join("\n")
}

/// Plain words for a recorded upstream event kind.
fn upstream_words(kind: &str) -> &'static str {
    match kind {
        "repository_unavailable" => "not found or private",
        "revision_missing" => "revision not found",
        "access_restricted" => "gated or private",
        _ => "unavailable",
    }
}

fn protected_words(event: &crate::vault::UpstreamEvent) -> String {
    if event.local_copies == 0 {
        return "no local copy was kept".into();
    }
    let copies = plural(event.local_copies, "local copy", "local copies");
    let replicas = plural(event.replicas, "replica", "replicas");
    if event.unreplicated_copies > 0 {
        format!(
            "{copies}, {replicas}; {} without a second copy",
            event.unreplicated_copies
        )
    } else {
        format!("{copies}, {replicas}")
    }
}

/// The date part of a `YYYY-MM-DDTHH:MM:SSZ` time.
fn day(time: &str) -> &str {
    time.get(..10).unwrap_or(time)
}

/// A commit is shortened; a branch or tag name is shown whole so two names stay distinct.
fn revision_label(revision: &str) -> String {
    if revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        short_id(revision)
    } else {
        revision.to_owned()
    }
}

pub fn render_setup(
    plan: &crate::vault::Setup,
    color: bool,
    columns: usize,
    default_location: bool,
) -> String {
    let created = plan.vault_id.is_some();
    let mut lines = vec![
        if created {
            verdict(color, columns, GREEN, "created", "  empty vault")
        } else {
            verdict(color, columns, GREEN, "preview", "  no files written")
        },
        field(columns, "models", &display_path(&plan.models)),
        field(columns, "catalog", &display_path(&plan.catalog)),
        field(columns, "downloads", &display_path(&plan.staging)),
        field(columns, "config", &display_path(&plan.config)),
        field(columns, "disk free", &human_pair(plan.available_bytes)),
        field(columns, "keep free", &human_pair(plan.reserve_bytes)),
        field(columns, "storage limit", &human_pair(plan.budget_bytes)),
        field(
            columns,
            "spare at limit",
            &human_pair(plan.spare_after_limit_bytes),
        ),
        field(
            columns,
            &format!("weekly limit ({})", plan.network_route),
            &human_pair(plan.weekly_limit_bytes),
        ),
    ];
    let width = columns.saturating_sub(2);
    for note in [
        "Transfers need approval and extra disk space.",
        "No downloads or scheduled checks.",
        "Check licenses, export controls and local law.",
    ] {
        lines.extend(
            wrap_words(note, width)
                .into_iter()
                .map(|s| format!("  {s}")),
        );
    }
    if created {
        lines.push(next_line(color, columns, "modelprepper status"));
        lines.extend(wrap_words("Keep the same --config if specified.", columns));
    } else {
        let amount = crate::settings::exact_size(plan.budget_bytes)
            .map(|s| s.replace(' ', ""))
            .unwrap_or_else(|| plan.budget_bytes.to_string());
        let flags = format!("--budget {amount} --yes");
        let command = format!("modelprepper setup {flags}");
        if default_location && command.len() <= columns {
            lines.push("To create this empty vault, run".into());
            lines.push(paint(color, CYAN, &command));
        } else {
            // Never interpolate user-controlled paths into a shell command or
            // suggest a default destination after previewing a different one.
            lines.extend(wrap_words("Repeat modelprepper setup with the same --root, --config and --reserve options. Use these flags",columns));
            lines.push(paint(color, CYAN, &flags));
        }
    }
    lines.join("\n")
}

pub fn render_config_created(path: &std::path::Path, color: bool, columns: usize) -> String {
    [
        verdict(color, columns, GREEN, "created", "  config"),
        field(columns, "path", &display_path(path)),
        "  vault not initialized".into(),
        next_line(color, columns, "modelprepper init --config <file>"),
    ]
    .join("\n")
}

/// Greedy word wrap; a word longer than the width gets its own line.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

pub fn render_settings(
    view: &crate::settings::SettingsView,
    color: bool,
    columns: usize,
) -> String {
    let width = view
        .settings
        .iter()
        .map(|setting| setting.label.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines = vec![
        verdict(color, columns, CYAN, "settings", ""),
        field(columns, "file", &display_path(&view.config_path)),
    ];
    let mut group = "";
    for setting in &view.settings {
        if setting.group != group {
            group = setting.group;
            lines.push(String::new());
            lines.push(paint(color, "1", group));
        }
        let label = format!("{:width$}", setting.label);
        lines.push(field(columns, &label, &setting.value));
        let mut about = setting.note.clone().unwrap_or_default();
        if let Some(key) = setting.key {
            let default = setting
                .default
                .as_deref()
                .map(|value| format!(", default {value}"))
                .unwrap_or_default();
            let placeholder = match key {
                "downloads-folder" => "<folder>",
                "check-frequency" => "<frequency>",
                "download-window" => "<HH:MM-HH:MM|always>",
                _ => "<size>",
            };
            let change = format!("change: settings set {key} {placeholder}{default}");
            about = if about.is_empty() {
                change
            } else {
                format!("{about}; {change}")
            };
        }
        let indent = " ".repeat(width + 4);
        for line in wrap_words(
            &sanitize_terminal(&about),
            columns.saturating_sub(width + 4).max(20),
        ) {
            lines.push(format!("{indent}{}", paint(color, "2", &line)));
        }
    }
    lines.push(String::new());
    lines.push(next_line(
        color,
        columns,
        "modelprepper settings set quota 400GB",
    ));
    lines.join("\n")
}

pub fn render_preset_change(
    change: &crate::settings::PresetChange,
    color: bool,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            GREEN,
            "preset applied",
            &format!("  {}", change.preset),
        ),
        field(columns, "file", &display_path(&change.config_path)),
    ];
    for item in &change.changes {
        lines.push(format!("  {}", sanitize_terminal(item)));
    }
    lines.extend(wrap_words(
        &sanitize_terminal(change.note),
        columns.saturating_sub(2).max(20),
    ));
    lines.push(next_line(color, columns, "modelprepper settings"));
    lines.join("\n")
}

pub fn render_runner_handoff(handoff: &crate::runner::RunnerHandoff, columns: usize) -> String {
    let mut lines = vec![
        format!(
            "Runner hand-off: {} ({})",
            sanitize_terminal(handoff.target),
            handoff.status
        ),
        format!(
            "  Model    {} ({})",
            sanitize_terminal(&handoff.repo_id),
            sanitize_terminal(&short_id(&handoff.resolved_revision))
        ),
        format!("  Folder   {}", sanitize_terminal(&handoff.bundle_dir)),
        format!(
            "  Provenance {} | offline task: {}",
            sanitize_terminal(&handoff.provenance),
            handoff.offline_task
        ),
        String::new(),
        "Commands (not executed):".into(),
    ];
    for cmd in &handoff.commands {
        lines.push(format!("  {}", sanitize_terminal(cmd)));
    }
    lines.push(format!(
        "  Read-only view: {}",
        sanitize_terminal(&handoff.view_export_command)
    ));
    lines.push(format!(
        "  Readiness hint: {}",
        sanitize_terminal(&handoff.readiness_hint)
    ));
    lines.push(String::new());
    for warning in &handoff.warnings {
        lines.extend(wrap_words(
            &format!("Warning: {}", sanitize_terminal(warning)),
            columns,
        ));
    }
    lines.join("\n")
}

pub fn render_locator_index(report: &crate::locator::LocatorIndexReport) -> String {
    let mut lines = vec![
        format!(
            "Recovery locator index: {} nominal, {} complete, {} independent origins",
            report.nominal_locator_count,
            report.complete_match_count,
            report.independent_origin_count
        ),
        format!(
            "  Index SHA256    {}",
            sanitize_terminal(&report.index_sha256)
        ),
        format!("  false_redundancy {}", report.false_redundancy),
    ];
    if let Some(ts) = &report.generated_at_utc {
        lines.push(format!("  Generated       {}", sanitize_terminal(ts)));
    }
    for group in &report.shared_origins {
        lines.push(format!(
            "  Shared origin   {} ({} locators: {})",
            sanitize_terminal(&group.origin),
            group.count,
            group
                .locator_uris
                .iter()
                .map(|u| sanitize_terminal(u))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    lines.push(format!(
        "  Guidance        {}",
        sanitize_terminal(&report.guidance)
    ));
    lines.join("\n")
}

pub fn render_setting_change(
    change: &crate::settings::SettingChange,
    color: bool,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            GREEN,
            "changed",
            &format!("  {}", change.key),
        ),
        field(columns, "was", &change.previous),
        field(columns, "now", &change.value),
        field(columns, "file", &display_path(&change.config_path)),
    ];
    if let Some(note) = &change.note {
        for line in wrap_words(&sanitize_terminal(note), columns.saturating_sub(2).max(20)) {
            lines.push(format!("  {line}"));
        }
    }
    lines.push(next_line(color, columns, "modelprepper settings"));
    lines.join("\n")
}

pub fn render_config_check(watches: usize, volumes: usize, color: bool, columns: usize) -> String {
    [
        verdict(color, columns, GREEN, "valid", "  config"),
        format!(
            "  {}  {}",
            plural(watches, "watch", "watches"),
            plural(volumes, "volume", "volumes")
        ),
        next_line(color, columns, "modelprepper init --config <file>"),
    ]
    .join("\n")
}

pub fn render_resolution(resolved: &crate::hub::Resolution, color: bool, columns: usize) -> String {
    let status = resolved.inventory.license.status;
    let (code, word) = if status == crate::inventory::EvidenceStatus::Matched {
        (GREEN, "pinned")
    } else if status == crate::inventory::EvidenceStatus::NoticePresent {
        (YELLOW, "notice_present")
    } else {
        (YELLOW, "unreviewed")
    };
    let source = &resolved.inventory.source;
    let mut lines = vec![
        verdict(
            color,
            columns,
            code,
            word,
            &format!(
                "  {} @ {}",
                source.repo_id,
                short_id(&source.resolved_revision)
            ),
        ),
        field(columns, "commit", &source.resolved_revision),
        field(columns, "layout", &resolved.inventory.layout),
        field(
            columns,
            "license",
            &format!(
                "{}  {}",
                resolved.inventory.license.license_id,
                evidence_name(resolved.inventory.license.status)
            ),
        ),
    ];
    lines.extend(terms_and_code_lines(
        &resolved.inventory.files,
        &resolved.terms_not_captured,
        resolved.inventory.tokenizer_directory.as_deref(),
        true,
        columns,
    ));
    let projectors = resolved
        .inventory
        .files
        .iter()
        .filter(|file| file.role == crate::inventory::Role::Projector)
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if !projectors.is_empty() {
        lines.push(field(columns, "projector", &projectors));
    }
    let unclassified = resolved
        .inventory
        .files
        .iter()
        .filter(|file| file.unclassified_safetensors())
        .count();
    if unclassified > 0 {
        lines.push(field(
            columns,
            "review",
            &format!("{unclassified} unclassified Safetensors files outside the weight selection"),
        ));
    }
    if let Some(base) = &resolved.inventory.base {
        lines.push(field(
            columns,
            "base",
            &format!(
                "{} @ {}",
                base.repo_id,
                base.revision.as_deref().unwrap_or("not established")
            ),
        ));
    }
    lines.push("  transfer not authorized".into());
    lines.push(next_line(
        color,
        columns,
        &format!(
            "modelprepper propose --config <file> --repo {} --revision <commit>",
            source.repo_id
        ),
    ));
    lines.join("\n")
}

fn excluded_sample(columns: usize, paths: &[String]) -> String {
    let shown = paths.len().min(3);
    let label = if shown < paths.len() {
        format!("excluded {} (showing {shown})", paths.len())
    } else {
        format!("excluded {}", paths.len())
    };
    field(columns, &label, &paths[..shown].join(", "))
}

pub fn render_verification(
    report: &crate::verify::Verification,
    color: bool,
    columns: usize,
) -> String {
    let (code, word) = if report.ok {
        (GREEN, "verified")
    } else {
        (RED, "mismatch")
    };
    let mut lines = vec![verdict(
        color,
        columns,
        code,
        word,
        &format!(
            "  {} @ {}",
            report.repo_id,
            short_id(&report.resolved_revision)
        ),
    )];
    if report.excluded.is_empty() {
        lines.push(format!("  matched {}  excluded 0", report.selected.len()));
    } else {
        lines.push(format!("  matched {}", report.selected.len()));
        lines.push(excluded_sample(columns, &report.excluded));
    }
    if !report.ok && !report.message.is_empty() {
        lines.push(field(columns, "files", &report.message));
    }
    let command = if report.ok {
        "modelprepper adopt --config <file> --plan <id> --path <dir> --copy"
    } else {
        "restore the named files, then run verify-local again"
    };
    lines.push(next_line(color, columns, command));
    lines.join("\n")
}

pub fn render_adoption(adoption: &crate::vault::Adoption, color: bool, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            GREEN,
            "preserved",
            &format!(
                "  {} @ {}",
                adoption.repo_id,
                short_id(&adoption.resolved_revision)
            ),
        ),
        field(
            columns,
            "files",
            &format!(
                "{}  {}  SHA-256 matched upstream",
                plural(adoption.file_count, "file", "files"),
                human_pair(adoption.size_bytes)
            ),
        ),
        field(columns, "primary", &display_path(&adoption.path)),
        field(
            columns,
            "mode",
            if adoption.moved { "moved" } else { "copied" },
        ),
        field(
            columns,
            "license",
            &format!("{}, text kept with the copy", adoption.license_id),
        ),
        field(columns, "provenance", adoption.provenance),
    ];
    if !adoption.excluded.is_empty() {
        lines.push(excluded_sample(columns, &adoption.excluded));
    }
    lines.push(next_line(
        color,
        columns,
        "modelprepper status --config <file>",
    ));
    lines.join("\n")
}

pub fn render_seal(seal: &crate::vault::Seal, color: bool, columns: usize) -> String {
    [
        verdict(
            color,
            columns,
            GREEN,
            "sealed",
            &format!("  {} @ {}", seal.repo_id, short_id(&seal.resolved_revision)),
        ),
        field(
            columns,
            "files",
            &format!(
                "{}  {}  bundle SHA-256/SHA-512",
                plural(seal.file_count, "file", "files"),
                human_pair(seal.size_bytes)
            ),
        ),
        field(columns, "primary", &display_path(&seal.path)),
        field(
            columns,
            "license",
            &format!("{}, text kept with the copy", seal.license_id),
        ),
        field(columns, "provenance", seal.provenance),
        next_line(
            color,
            columns,
            "modelprepper readiness --recipe <file> --path <dir>",
        ),
    ]
    .join("\n")
}

pub fn render_replica(replica: &crate::vault::Replica, color: bool, columns: usize) -> String {
    [
        verdict(
            color,
            columns,
            GREEN,
            "replicated",
            &format!(
                "  {} @ {}",
                replica.repo_id,
                short_id(&replica.resolved_revision)
            ),
        ),
        field(
            columns,
            "files",
            &format!(
                "{}  {}  bundle SHA-256/SHA-512",
                plural(replica.file_count, "file", "files"),
                human_pair(replica.size_bytes)
            ),
        ),
        field(columns, "replica", &display_path(&replica.path)),
        field(columns, "provenance", &replica.provenance),
        field(columns, "failure domain", replica.failure_domain),
        next_line(
            color,
            columns,
            &format!(
                "modelprepper verify-sealed --config <file> --plan <id> --volume {}",
                replica.volume_label
            ),
        ),
    ]
    .join("\n")
}

pub fn render_registration(
    r: &crate::vault::VolumeRegistration,
    color: bool,
    columns: usize,
) -> String {
    let preview = r.status == "volume_preview";
    let mut lines = vec![
        verdict(
            color,
            columns,
            if preview { CYAN } else { GREEN },
            if preview { "preview" } else { "registered" },
            "  backup volume",
        ),
        field(columns, "label", &r.label),
        format!("  vault  {}", r.vault_id),
        format!(
            "  config  {}",
            sanitize_terminal(&r.config.display().to_string())
        ),
        format!(
            "  folder  {}",
            sanitize_terminal(&r.path.display().to_string())
        ),
        field(columns, "free", &human_pair(r.available_bytes)),
        field(columns, "reserve", &human_pair(r.reserve_bytes)),
    ];
    if !r.shared_with.is_empty() {
        lines.push(format!(
            "  Shared filesystem with {}. Copies can fail together.",
            sanitize_terminal(&r.shared_with.join(", "))
        ));
    }
    lines.push("  No models copied or downloads approved.".into());
    if preview {
        lines.push("  Check the mounted disk. Repeat the command with".into());
        lines.push(format!("  --confirm {}", r.confirmation));
    } else {
        lines.push("  Save the updated config and a fresh catalog backup.".into());
        lines.push(format!("  Use replica with --volume {}", r.label));
    }
    lines.join("\n")
}

pub fn render_catalog_restore(
    report: &crate::vault::CatalogRestore,
    color: bool,
    columns: usize,
) -> String {
    [
        verdict(color, columns, GREEN, "restored", "  catalog snapshot"),
        field(columns, "vault", &report.vault_id),
        field(columns, "snapshot", &display_path(&report.snapshot)),
        field(columns, "catalog", &display_path(&report.catalog_path)),
        field(columns, "size", &human_pair(report.size_bytes)),
        field(columns, "sha256", &report.sha256),
        field(columns, "models", &report.custody_count.to_string()),
        field(columns, "replicas", &report.replica_count.to_string()),
        next_line(color, columns, "modelprepper status --config <file>"),
    ]
    .join("\n")
}

pub fn render_catalog_backup(
    backup: &crate::vault::CatalogBackup,
    color: bool,
    columns: usize,
) -> String {
    [
        verdict(color, columns, GREEN, "saved", "  private catalog snapshot"),
        field(columns, "vault", &backup.vault_id),
        field(columns, "file", &display_path(&backup.output)),
        field(columns, "size", &human_pair(backup.size_bytes)),
        field(columns, "SHA-256", &backup.sha256),
        next_line(
            color,
            columns,
            "retain the checksum and config with the private backup",
        ),
    ]
    .join("\n")
}

pub fn render_rebuild(rebuild: &crate::vault::Rebuild, color: bool, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            if rebuild.status == "rebuilt" {
                GREEN
            } else {
                YELLOW
            },
            rebuild.status,
            &format!("  vault {}", short_id(&rebuild.vault_id)),
        ),
        field(
            columns,
            "custody",
            &format!("{} recorded", rebuild.custody_count),
        ),
        field(
            columns,
            "replicas",
            &format!("{} recorded", rebuild.replica_count),
        ),
        field(
            columns,
            "damaged",
            &if rebuild.damaged.is_empty() {
                "none".into()
            } else {
                rebuild.damaged.join(", ")
            },
        ),
        field(
            columns,
            "conflicts",
            &if rebuild.conflicts.is_empty() {
                "none".into()
            } else {
                rebuild.conflicts.join(", ")
            },
        ),
        field(columns, "approval", "not transferred"),
        next_line(color, columns, "modelprepper status --config <file>"),
    ];
    for repo in &rebuild.unknown_upstream_history {
        lines.insert(
            lines.len() - 1,
            field(
                columns,
                "history",
                &format!("unknown after recovery  {repo}  keep copies"),
            ),
        );
    }
    if !rebuild.offline_volumes.is_empty() {
        lines.insert(
            5,
            field(columns, "offline", &rebuild.offline_volumes.join(", ")),
        );
    }
    for (name, values) in [
        ("unbundled", &rebuild.unbundled_directories),
        ("unconfirmed", &rebuild.unconfirmed_copies),
    ] {
        if !values.is_empty() {
            lines.insert(lines.len() - 1, field(columns, name, &values.join(", ")));
        }
    }
    lines.join("\n")
}

pub fn render_tool_guide(report: &crate::tool_guide::GuideReport) -> String {
    let mut lines = vec!["Offline preparation checklist. No vault or network access.".to_owned()];
    for guide in report.guides {
        lines.push(format!("\n{} ({})", guide.title, guide.id));
        for item in guide.files {
            lines.push(format!("  - {item}"));
        }
        lines.push(format!("  Test: {}", guide.test));
        lines.push(format!("  Fallback: {}", guide.fallback));
        for source in guide.sources {
            lines.push(format!("  {source}"));
        }
    }
    lines.push(
        "\nPrepare a dedicated folder. See modelprepper keep-tools --help for the preview command."
            .into(),
    );
    lines.join("\n")
}

pub fn render_protect_change(change: &crate::vault::ProtectChange) -> String {
    let mut lines = vec![
        if change.action == "protected" {
            "Revision explicitly protected"
        } else {
            "Explicit protection removed"
        }
        .to_owned(),
        format!(
            "  Model  {} @ {}",
            sanitize_terminal(&change.repo_id),
            sanitize_terminal(&change.resolved_revision)
        ),
        format!("  Plan   {}", sanitize_terminal(&change.plan_id)),
    ];
    if !change.reason.is_empty() {
        lines.push(format!("  Reason {}", sanitize_terminal(&change.reason)));
    }
    lines.push(format!(
        "  Recovery sidecar  {}",
        if change.sidecar_synced {
            "synced"
        } else {
            "catalog only (mounted writable volume needed for sidecar)"
        }
    ));
    lines.push("All saved models remain kept by default. No files were deleted.".into());
    lines.join("\n")
}

pub fn render_protected(report: &crate::vault::ProtectedReport) -> String {
    if report.protected.is_empty() {
        return "No explicitly protected revisions. Every saved model stays kept by default; use modelprepper protect --plan <id> to pin one.".into();
    }
    let mut lines = vec![format!(
        "Explicitly protected revisions ({})",
        report.protected.len()
    )];
    for item in &report.protected {
        lines.push(format!(
            "\n  {} ({})  volume: {}  pinned: {}",
            sanitize_terminal(&item.repo_id),
            sanitize_terminal(&short_id(&item.plan_id)),
            sanitize_terminal(&item.volume_label),
            sanitize_terminal(&item.protected_at_utc)
        ));
        if !item.reason.is_empty() {
            lines.push(format!("    Reason  {}", sanitize_terminal(&item.reason)));
        }
    }
    lines.join("\n")
}

pub fn render_retention_preview(report: &crate::vault::RetentionPreviewReport) -> String {
    let mut lines = vec![
        format!(
            "Retention preview (dry run)  mode: {}  keep-revisions: {}",
            report.policy.mode.as_str(),
            report.policy.keep_revisions
        ),
        format!(
            "  Protected stash  {} copy(ies), {} / {} cap{}",
            report.stash_count,
            human_pair(report.stash_bytes),
            human_pair(report.policy.stash_cap_bytes),
            if report.stash_over_cap {
                " (over cap)"
            } else {
                ""
            }
        ),
        format!(
            "  Regular pool     {} copy(ies), {} ({} candidate(s), {} reclaimable)",
            report.regular_count,
            human_pair(report.regular_bytes),
            report.candidate_count,
            human_pair(report.reclaimable_bytes)
        ),
    ];
    for entry in &report.entries {
        let state = if entry.candidate_for_removal {
            "candidate (requires live upstream re-check)"
        } else {
            "kept"
        };
        if entry.keep_reasons.is_empty() {
            lines.push(format!(
                "  {} ({})  [{}]  {}",
                sanitize_terminal(&entry.repo_id),
                sanitize_terminal(&short_id(&entry.plan_id)),
                entry.pool,
                state
            ));
        } else {
            lines.push(format!(
                "  {} ({})  [{}]  {}  {}",
                sanitize_terminal(&entry.repo_id),
                sanitize_terminal(&short_id(&entry.plan_id)),
                entry.pool,
                state,
                entry.keep_reasons.join(", ")
            ));
        }
    }
    lines.push(format!("  Note  {}", sanitize_terminal(&report.guidance)));
    lines.join("\n")
}

pub fn render_locator_qualification(report: &crate::locator::LocatorQualificationReport) -> String {
    let mut lines = vec![
        format!("Recovery locator qualification: {}", report.coverage),
        report.scope_note().into(),
        format!("  Signature       {}", report.signature_label()),
        format!(
            "  Source          {} ({})",
            sanitize_terminal(&report.source_id),
            sanitize_terminal(report.source_release.as_deref().unwrap_or("unversioned"))
        ),
        format!(
            "  Manifest        {} ({} / {})",
            sanitize_terminal(&report.manifest_repo_id),
            sanitize_terminal(&short_id(&report.manifest_revision)),
            sanitize_terminal(&report.manifest_representation)
        ),
        format!(
            "  Manifest SHA256 {}",
            sanitize_terminal(&report.manifest_sha256)
        ),
        format!(
            "  Files           {} matched, {} uncomparable, {} missing, {} conflicting",
            report.matched_files,
            report.uncomparable_files,
            report.missing_files,
            report.conflicting_files
        ),
    ];
    if !report.blockers.is_empty() {
        lines.push(format!("  Blockers        {}", report.blockers.join(", ")));
    }
    lines.push("  Note            Offline metadata check only. Does not contact peers, approve transfers, or prove local bytes; run verify-local --config --plan on any donor folder.".into());
    lines.join("\n")
}

pub fn render_news_inbox(report: &crate::news::NewsInboxReport) -> String {
    let mut lines = vec![
        format!(
            "Model news inbox ({} item(s), {} feed(s), ref {})",
            report.items.len(),
            report.feeds.len(),
            sanitize_terminal(&report.reference_date)
        ),
        format!(
            "  Sources         {} publisher, {} release files, {} independent ({} unavailable)",
            report.publisher_announcement_count,
            report.release_files_count,
            report.independent_reporting_count,
            report.unavailable_feed_count
        ),
        format!(
            "  Flags           {} repeated, {} contradictory, {} deceptive link(s), {} stale",
            report.deduplicated_stories,
            report.contradictory_stories,
            report.deceptive_link_count,
            report.stale_item_count
        ),
        format!(
            "  Dates           {} undated, {} future, {} feed(s) without recent items",
            report.unknown_date_item_count,
            report.future_date_item_count,
            report.feeds_without_recent_items
        ),
    ];
    if !report.contradictions.is_empty() {
        lines.push(format!(
            "  Contradictions  {}",
            report
                .contradictions
                .iter()
                .map(|c| sanitize_terminal(&c.subject))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for item in &report.items {
        let mut tags = Vec::new();
        if item.repeated_count > 1 {
            tags.push("repeated");
        }
        if item.contradictory {
            tags.push("contradictory");
        }
        if item.deceptive_link {
            tags.push("deceptive-link");
        }
        if matches!(item.freshness, crate::news::NewsFreshness::Future) {
            tags.push("future");
        }
        if item.stale {
            tags.push("stale");
        }
        let suffix = if tags.is_empty() {
            String::new()
        } else {
            format!("  [{}]", tags.join(", "))
        };
        lines.push(format!(
            "  - {} ({}){suffix}",
            sanitize_terminal(&item.title),
            sanitize_terminal(item.published_date.as_deref().unwrap_or("undated"))
        ));
    }
    lines.push(format!("  Note            {}", report.guidance));
    lines.join("\n")
}

pub fn render_discovery_comparison(
    report: &crate::hub_discovery::DiscoveryComparison<'_>,
) -> String {
    use crate::hub_discovery::RevisionChange;
    let mut lines = vec![format!(
        "Hub changes from {} to {} ({})",
        sanitize_terminal(report.previous_at_utc),
        sanitize_terminal(report.current_at_utc),
        report.sort.field()
    )];
    if report.previous_partial || report.current_partial {
        lines.push("  Partial scan. Keep the last complete baseline.".into());
    }
    for row in &report.changes {
        let label = match row.revision {
            RevisionChange::NewlyObserved => "newly observed",
            RevisionChange::CommitChanged => "commit changed",
            RevisionChange::SameCommit => "same commit",
            RevisionChange::Unknown => "unknown revision",
        };
        let item = row.candidate;
        let access = if row.access_flags_changed {
            " / access flags changed"
        } else {
            ""
        };
        lines.push(format!(
            "  {}  {label}{access}  {}",
            sanitize_terminal(&item.repo_id),
            sanitize_terminal(item.commit.as_deref().unwrap_or("unknown"))
        ));
    }
    lines.push(format!(
        "  {} unchanged, {} not observed",
        report.unchanged, report.not_observed
    ));
    lines.push(report.guidance.into());
    lines.join("\n")
}

pub fn render_hub_discovery(report: &crate::hub_discovery::DiscoverySnapshot) -> String {
    let status = if report.partial {
        "partial"
    } else {
        "complete"
    };
    let mut lines = vec![
        format!(
            "Hub discovery snapshot ({}, {} candidate(s), {} page(s), {})",
            status,
            report.candidates.len(),
            report.pages_fetched,
            sanitize_terminal(&report.retrieved_at_utc)
        ),
        format!(
            "  Host / route    {}  ({})",
            sanitize_terminal(&report.publisher_host),
            sanitize_terminal(&report.network_route)
        ),
    ];
    if let Some(reason) = &report.interrupted_reason {
        lines.push(format!("  Interrupted     {}", sanitize_terminal(reason)));
    }
    for cand in &report.candidates {
        let mut flags = Vec::new();
        if let Some(sort) = report.sort {
            let date = match sort {
                crate::hub_discovery::DiscoverySort::Created => &cand.created_at,
                crate::hub_discovery::DiscoverySort::Modified => &cand.last_modified,
            };
            flags.push(format!(
                "{} {} {}",
                sort.field(),
                sanitize_terminal(date.as_deref().unwrap_or("unknown")),
                sanitize_terminal(cand.commit.as_deref().unwrap_or("unknown revision"))
            ));
        }
        if let Some(tag) = &cand.pipeline_tag {
            flags.push(sanitize_terminal(tag));
        }
        if cand.gated {
            flags.push("gated".into());
        }
        if cand.private {
            flags.push("private".into());
        }
        let suffix = if flags.is_empty() {
            String::new()
        } else {
            format!("  [{}]", flags.join(", "))
        };
        lines.push(format!(
            "  {}. {}{suffix}",
            cand.position.saturating_add(1),
            sanitize_terminal(&cand.repo_id)
        ));
    }
    lines.push(format!(
        "  Note            {}",
        sanitize_terminal(&report.guidance)
    ));
    lines.join("\n")
}

pub fn render_languages(report: &crate::i18n::LanguageCatalogReport) -> String {
    let dir = match report.active.direction {
        crate::i18n::TextDirection::Ltr => "ltr",
        crate::i18n::TextDirection::Rtl => "rtl",
    };
    let status = match report.active.status {
        crate::i18n::TranslationStatus::Verified => "verified",
        crate::i18n::TranslationStatus::Draft => "draft",
    };
    let mut lines = vec![
        format!(
            "Offline languages ({} compiled)  active: {} ({}, {}, {})",
            report.locales.len(),
            report.active.tag,
            report.active.native_name,
            dir,
            status
        ),
        String::new(),
        "Core notices:".into(),
    ];
    for msg in &report.messages {
        lines.push(format!("  {}", sanitize_terminal(msg.text)));
    }
    lines.push(String::new());
    lines.push("Available offline locales:".into());
    for loc in &report.locales {
        let ldir = match loc.direction {
            crate::i18n::TextDirection::Ltr => "ltr",
            crate::i18n::TextDirection::Rtl => "rtl",
        };
        let lstatus = match loc.status {
            crate::i18n::TranslationStatus::Verified => "verified",
            crate::i18n::TranslationStatus::Draft => "draft",
        };
        lines.push(format!(
            "  {:<5} {}  [{}, {}, {}/{}]",
            loc.tag, loc.native_name, ldir, lstatus, loc.translated_keys, loc.total_keys
        ));
    }
    lines.join("\n")
}

pub fn render_tool_link_change(change: &crate::vault::ToolLinkChange) -> String {
    let mut lines = vec![
        if change.action == "linked" {
            "Linked model plan to tool set"
        } else {
            "Removed model-to-tool link"
        }
        .to_owned(),
        format!(
            "  Model  {} ({})",
            sanitize_terminal(&change.model_repo_id),
            sanitize_terminal(&change.model_plan_id)
        ),
        format!(
            "  Tools  {} ({})",
            sanitize_terminal(&change.tool_repo_id),
            sanitize_terminal(&change.tool_plan_id)
        ),
    ];
    if !change.note.is_empty() {
        lines.push(format!("  Note  {}", sanitize_terminal(&change.note)));
    }
    lines.push(format!(
        "  Saved  {}  Verified  unchecked  Tested  {}",
        if change.saved { "yes" } else { "no" },
        change.tested
    ));
    lines.push("Catalog link only. Nothing hashed, installed or executed.".into());
    lines.join("\n")
}

pub fn render_tool_links(report: &crate::vault::ToolLinksReport) -> String {
    let mut lines = vec![format!(
        "Linked model plans and tool sets ({})",
        report.links.len()
    )];
    for (label, copies) in [
        ("Models without linked tools", &report.unlinked_models),
        (
            "Tool sets without linked models",
            &report.unlinked_tool_sets,
        ),
    ] {
        if !copies.is_empty() {
            lines.push(format!("{label} ({})", copies.len()));
            for copy in copies {
                lines.push(format!(
                    "  {}  {}",
                    sanitize_terminal(&copy.repo_id),
                    sanitize_terminal(&copy.plan_id)
                ));
            }
        }
    }
    if report.links.is_empty()
        || !report.unlinked_models.is_empty()
        || !report.unlinked_tool_sets.is_empty()
    {
        lines.push("Use modelprepper link-tools to associate a preserved model with a kept tool set. Unlinked plans are not hashed.".into());
    }
    for link in &report.links {
        lines.push(format!(
            "\n  Model  {} ({})  saved: yes  verified: {}  replicas: {}",
            sanitize_terminal(&link.model.repo_id),
            sanitize_terminal(&short_id(&link.model.plan_id)),
            link.model.verification,
            link.model.replica_count
        ));
        if let Some(detail) = &link.model.verification_detail {
            lines.push(format!("    Detail  {}", sanitize_terminal(detail)));
        }
        lines.push(format!(
            "  Tools  {} ({})  saved: yes  verified: {}  replicas: {}",
            sanitize_terminal(&link.tools.repo_id),
            sanitize_terminal(&short_id(&link.tools.plan_id)),
            link.tools.verification,
            link.tools.replica_count
        ));
        if let Some(detail) = &link.tools.verification_detail {
            lines.push(format!("    Detail  {}", sanitize_terminal(detail)));
        }
        if !link.note.is_empty() {
            lines.push(format!("  Note   {}", sanitize_terminal(&link.note)));
        }
        lines.push(format!("  Tested {}", link.tested));
    }
    if !report.verified_requested && !report.links.is_empty() {
        lines.push("\nPass --verify to hash linked model and tool files on disk.".into());
    }
    lines.push(
        "Nothing installed or executed. Run an offline task test to confirm runtime compatibility."
            .into(),
    );
    lines.join("\n")
}

pub fn render_tool_restore(r: &crate::vault::ToolRestore) -> String {
    let mut lines = vec![
        if r.restored {
            "Tool files restored"
        } else {
            "Review tool restore"
        }
        .to_owned(),
        format!("  Plan  {}", r.plan_id),
        format!(
            "  Source  {}",
            sanitize_terminal(&r.source.display().to_string())
        ),
        format!(
            "  New folder  {}",
            sanitize_terminal(&r.destination.display().to_string())
        ),
        format!("  {} files, {} bytes", r.files.len(), r.size_bytes),
    ];
    lines.extend(
        r.files
            .iter()
            .map(|f| format!("  {}", sanitize_terminal(f))),
    );
    lines.push("Local file contents only. Nothing installed or executed.".into());
    if r.restored {
        lines.push("Verify publisher and license before use. Test with networking off.".into());
    } else {
        lines.push(format!(
            "Review the destination and files. Repeat with --confirm {}",
            r.preview
        ));
    }
    lines.join("\n")
}

pub fn render_tools(report: &crate::vault::ToolReceipt) -> String {
    let mut lines = vec![
        if report.saved {
            "Tool files saved"
        } else {
            "Tool files preview"
        }
        .to_string(),
        format!("  Name  {}", sanitize_terminal(&report.repo_id)),
        format!(
            "  Source  {}",
            sanitize_terminal(&report.source.display().to_string())
        ),
        format!(
            "  Destination  {}",
            sanitize_terminal(&report.destination.display().to_string())
        ),
        format!(
            "  {} files, {} bytes",
            report.files.len(),
            report.size_bytes
        ),
    ];
    for file in &report.files {
        lines.push(format!("  {}", sanitize_terminal(file)));
    }
    lines.push("Local bytes only. No publisher authentication, installation or execution.".into());
    if report.saved {
        lines.push(format!(
            "Verify with the same configuration and verify-sealed --plan {}",
            report.plan_id
        ));
        lines.push(format!(
            "Preview recovery with restore-tools --plan {} --parent PATH",
            report.plan_id
        ));
    } else {
        lines.push(format!(
            "Review every file. To copy, repeat with --confirm {}",
            report.preview
        ));
    }
    lines.join("\n")
}

pub fn render_import(
    imported: &crate::vault::BaselineImport,
    color: bool,
    columns: usize,
) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            GREEN,
            "imported",
            &format!(
                "  {} @ {}",
                imported.repo_id,
                short_id(&imported.resolved_revision)
            ),
        ),
        field(
            columns,
            "files",
            &format!(
                "{}  {}",
                plural(imported.file_count, "file", "files"),
                human_pair(imported.size_bytes)
            ),
        ),
        field(columns, "path", &display_path(&imported.path)),
        field(columns, "provenance", imported.provenance),
    ];
    if let Some(plan) = &imported.consistent_with {
        lines.insert(
            4,
            field(
                columns,
                "consistent",
                &format!("bytes match {}", short_id(plan)),
            ),
        );
    }
    lines.push(next_line(
        color,
        columns,
        "modelprepper status --config <file>",
    ));
    lines.join("\n")
}

pub fn render_watch(report: &crate::vault::WatchReport, color: bool, columns: usize) -> String {
    let count = report.entries.len();
    let mut lines = vec![
        verdict(
            color,
            columns,
            if report.ok { GREEN } else { RED },
            report.status,
            &format!("  {count} {}", if count == 1 { "entry" } else { "entries" }),
        ),
        field(
            columns,
            "period",
            &format!(
                "{}  {} charged",
                report.period_start,
                human_pair(report.charged_bytes)
            ),
        ),
    ];
    if report.entries.is_empty() {
        lines.push(field(columns, "entries", "nothing fetched"));
    } else {
        for entry in &report.entries {
            let revision = entry
                .resolved_revision
                .as_deref()
                .unwrap_or(&entry.requested_revision);
            let plan = entry
                .plan_id
                .as_deref()
                .map(short_id)
                .unwrap_or_else(|| "no plan".into());
            // Two watches of one repository and revision differ only in what they keep.
            let kept = if !entry.selection.is_empty() {
                format!("  GGUF {}", entry.selection.join(", "))
            } else if let Some(profile) = &entry.files_profile {
                format!("  {profile}")
            } else {
                String::new()
            };
            lines.push(field(
                columns,
                entry.action,
                &format!("{} @ {}  {plan}{kept}", entry.repo_id, short_id(revision)),
            ));
            if !matches!(
                entry.action,
                "fetched" | "unchanged" | "proposed" | "paused" | "rejected"
            ) || (entry.action == "proposed" && entry.detail.contains("grant was dropped"))
            {
                lines.push(field(
                    columns,
                    "detail",
                    &crate::runtime::terminal_field(&entry.detail),
                ));
            }
            if let (Some(kind), Some(copies)) = (entry.upstream_event, entry.protected_copies) {
                lines.push(field(
                    columns,
                    "upstream",
                    &format!(
                        "{} recorded  {} protected",
                        upstream_words(kind),
                        plural(copies, "local copy", "local copies")
                    ),
                ));
            }
        }
    }
    let proposed = report
        .entries
        .iter()
        .any(|entry| entry.action == "proposed");
    let command = if proposed {
        "modelprepper decide --config <file> --plan <id> --decision approve"
    } else {
        "modelprepper status --config <file>"
    };
    lines.push(next_line(color, columns, command));
    lines.join("\n")
}

pub fn render_update(report: &crate::update::UpdateReport, color: bool, columns: usize) -> String {
    let tone = if matches!(report.status, "updated" | "up_to_date") {
        GREEN
    } else {
        YELLOW
    };
    let mut lines = vec![
        verdict(color, columns, tone, report.status, ""),
        field(columns, "current", &report.current_version),
    ];
    if let Some(target) = &report.target_version {
        let label = if report.prerelease {
            "target"
        } else {
            "latest"
        };
        lines.push(field(columns, label, target));
    }
    if let Some(url) = &report.release_url {
        lines.push(field(columns, "notes", url));
    }
    if let Some(asset) = &report.asset_name {
        lines.push(field(columns, "asset", asset));
    }
    if let Some(sha) = &report.sha256 {
        lines.push(field(columns, "sha256", &short_id(sha)));
    }
    if let Some(sha512) = &report.sha512 {
        lines.push(field(columns, "sha512", &short_id(sha512)));
    }
    if let Some(guidance) = &report.guidance {
        lines.push(field(columns, "guidance", guidance));
    }
    let next = match report.status {
        "update_available" if report.prerelease => match &report.target_tag {
            Some(tag) => format!("modelprepper update --version {tag}"),
            None => "modelprepper update --version <tag>".into(),
        },
        "update_available" => "modelprepper update".into(),
        "cancelled" => "modelprepper update --check".into(),
        "source_checkout" => "cargo build --locked --release".into(),
        _ => "modelprepper --version".into(),
    };
    lines.push(next_line(color, columns, &next));
    lines.join("\n")
}

pub fn render_schedule_status(
    status: &crate::schedule::ScheduleStatus,
    color: bool,
    columns: usize,
) -> String {
    let code = match status.state {
        "active" => GREEN,
        "paused" | "drifted" | "absent" => YELLOW,
        _ => RED,
    };
    let mut lines = vec![verdict(color, columns, code, status.state, "")];
    lines.push(field(
        columns,
        "host",
        match status.host {
            crate::schedule::Host::Systemd => "systemd",
            crate::schedule::Host::Launchd => "launchd",
            crate::schedule::Host::TaskScheduler => "task scheduler",
        },
    ));
    lines.push(field(
        columns,
        "installed",
        if status.installed { "yes" } else { "no" },
    ));
    lines.push(field(
        columns,
        "enabled",
        match status.enabled {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        },
    ));
    lines.push(field(
        columns,
        "matches config",
        if status.matches_config { "yes" } else { "no" },
    ));
    lines.push(field(columns, "frequency", status.frequency.as_str()));
    lines.push(field(columns, "calendar", &status.calendar));
    lines.push(field(columns, "download UTC", &status.download_window_utc));
    lines.push(field(columns, "watches", &status.watch_count.to_string()));
    lines.push(field(
        columns,
        "next run",
        status.next_run.as_deref().unwrap_or("unknown"),
    ));
    lines.push(field(
        columns,
        if status.host == crate::schedule::Host::Systemd {
            "last trigger"
        } else {
            "last run"
        },
        status.last_run.as_deref().unwrap_or("none recorded"),
    ));
    lines.push(field(columns, "preview", &status.preview));
    lines.push(next_line(color, columns, &status.missed_check_guidance));
    lines.join("\n")
}

pub fn render_schedule(
    report: &crate::schedule::ScheduleReport,
    color: bool,
    columns: usize,
) -> String {
    let (code, word) = match report.action.as_str() {
        "installed" => (GREEN, "installed"),
        "removed" => (GREEN, "removed"),
        "resumed" => (GREEN, "resumed"),
        "paused" => (YELLOW, "paused"),
        "absent" => (YELLOW, "absent"),
        _ => (YELLOW, "preview"),
    };
    let mut lines = vec![verdict(color, columns, code, word, "")];
    lines.push(field(
        columns,
        "host",
        match report.host {
            crate::schedule::Host::Systemd => "systemd",
            crate::schedule::Host::Launchd => "launchd",
            crate::schedule::Host::TaskScheduler => "task scheduler",
        },
    ));
    if !report.calendar.is_empty() {
        let when = if report.timezone.is_empty() {
            report.calendar.clone()
        } else {
            format!("{} {}", report.calendar, report.timezone)
        };
        lines.push(field(columns, "when", &when));
    }
    if !report.command.is_empty() {
        lines.push(field(columns, "watches", &report.watch_count.to_string()));
        lines.push(field(columns, "download UTC", &report.download_window_utc));
        lines.push(field(columns, "timing", &report.window_advice));
        lines.push(field(columns, "command", &report.command.join(" ")));
    }
    if !report.config.is_empty() {
        lines.push(field(columns, "config", &report.config));
    }
    if !report.stage.is_empty() {
        lines.push(field(columns, "stage", &report.stage));
    }
    if !report.working_directory.is_empty() {
        lines.push(field(columns, "workdir", &report.working_directory));
    }
    if !report.process_limit.is_empty() {
        lines.push(field(columns, "limit", &report.process_limit));
    }
    if !report.preview.is_empty() {
        lines.push(field(columns, "preview", &report.preview));
    }
    let next = match report.action.as_str() {
        "preview" => "modelprepper schedule install --preview <digest>",
        "installed" => "modelprepper schedule remove",
        _ => "modelprepper schedule preview",
    };
    lines.push(next_line(color, columns, next));
    lines.join("\n")
}

pub fn render_collection(
    report: &crate::collection::CollectionReport,
    color: bool,
    columns: usize,
) -> String {
    let word = if !report.supported {
        "unsupported"
    } else {
        match report.action {
            "stored" => "stored",
            "show" => "shown",
            "removed" => "removed",
            _ => "preview",
        }
    };
    let mut lines = vec![verdict(color, columns, YELLOW, word, "  offline")];
    if !report.name.is_empty() {
        lines.push(field(columns, "name", &report.name));
    }
    if let Some(replica) = &report.replica {
        lines.push(field(columns, "replica", replica));
    }
    if report.action == "stored" {
        lines.push(field(
            columns,
            "replaced",
            if report.replaced { "yes" } else { "no" },
        ));
    }
    lines.push(field(columns, "entries", &report.entries.len().to_string()));
    lines.push(field(
        columns,
        "ceilings",
        &report.ceilings.len().to_string(),
    ));
    for ceiling in &report.ceilings {
        lines.push(field(
            columns,
            "ceiling",
            &format!("{}  {} bytes  not applied", ceiling.category, ceiling.bytes),
        ));
    }
    for entry in &report.entries {
        let note = if entry.note.is_empty() {
            String::new()
        } else {
            format!("  {}", entry.note)
        };
        let representation = entry.representation.as_deref().unwrap_or("unspecified");
        let base = if let Some(repo) = entry.base_repo.as_deref() {
            match entry.base_revision.as_deref() {
                Some(revision) => format!("base {repo}@{revision} not preserved"),
                None => format!("base {repo} revision not established"),
            }
        } else {
            "base not declared".to_string()
        };
        let categories = if entry.categories.is_empty() {
            "uncategorized".to_string()
        } else {
            format!("categories {}", entry.categories.join(","))
        };
        let evidence = match entry.evidence.as_deref() {
            Some("present") => "evidence present not checked",
            Some("missing") => "evidence missing not checked",
            _ => "evidence not stated",
        };
        let provenance = match entry.provenance.as_deref() {
            Some(text) => format!("provenance {text} not verified"),
            None => "provenance not stated".to_string(),
        };
        let evaluation = match entry.evaluation.as_ref() {
            None => "evaluation not attributed".to_string(),
            Some(evaluation) => format!(
                "evaluation {}: {} = {} not ranked",
                evaluation.source, evaluation.name, evaluation.value
            ),
        };
        lines.push(field(
            columns,
            "entry",
            &format!(
                "{}  {}  {representation}  unresolved  {base}  {categories}  {evaluation}  {evidence}  {provenance}{note}",
                entry.repo_id, entry.revision
            ),
        ));
    }
    lines.push(field(
        columns,
        "shared",
        &report.shared_bases.len().to_string(),
    ));
    for shared in &report.shared_bases {
        lines.push(field(
            columns,
            "group",
            &format!(
                "{}@{}  {} entries  not deduplicated",
                shared.base_repo, shared.base_revision, shared.entry_count
            ),
        ));
    }
    let next = match (report.supported, report.action) {
        (false, "store") => "this schema is not stored",
        (true, "removed") => "archived revisions stay",
        (true, "stored" | "show") => "this list is not resolved or downloaded",
        _ => "this preview does not download or resolve",
    };
    lines.push(next_line(color, columns, next));
    lines.join("\n")
}

pub fn render_collection_list(
    page: &crate::collection::CollectionList,
    color: bool,
    columns: usize,
) -> String {
    let word = if page.collections.is_empty() {
        "none"
    } else {
        "listed"
    };
    let mut lines = vec![verdict(color, columns, YELLOW, word, "  offline")];
    for item in &page.collections {
        let replica = item.replica.as_deref().unwrap_or("no replica");
        lines.push(field(
            columns,
            "collection",
            &format!(
                "{}  {}  {replica}  not ranked",
                item.name,
                plural(
                    usize::try_from(item.entry_count).unwrap_or(usize::MAX),
                    "entry",
                    "entries",
                )
            ),
        ));
    }
    if let Some(after) = &page.next_after {
        lines.push(field(columns, "after", after));
    }
    let next = if page.collections.is_empty() {
        "modelprepper collection store --config <file> --file <file>"
    } else {
        "modelprepper collection show --config <file> --name <name>"
    };
    lines.push(next_line(color, columns, next));
    lines.join("\n")
}

pub fn render_inspection(report: &crate::vault::GgufInspection, columns: usize) -> String {
    let mut lines = vec![
        format!("GGUF structure  {} ({})", report.status, report.reason),
        format!("  bundle  {}", report.bundle_id),
        field(
            columns,
            "coverage",
            &format!("{} selected, {} skipped", report.selected, report.skipped),
        ),
    ];
    for file in &report.files {
        lines.push(field(columns, "file", &file.path));
        lines.push(field(
            columns,
            "layout",
            &format!("{} ({})", file.status, file.reason),
        ));
        lines.push(field(columns, "template", file.template_comparison));
        if let Some(sha) = &file.template_sha256 {
            lines.push(format!("  SHA-256  {sha}"));
        }
    }
    lines.push(
        "No integrity check or runtime approval. Verify bytes separately with verify-sealed."
            .into(),
    );
    lines.join("\n")
}

pub fn render_sealed(
    report: &crate::vault::SealedVerification,
    color: bool,
    columns: usize,
) -> String {
    let (code, word) = if report.action == "offline" {
        (YELLOW, "offline")
    } else if report.matched {
        (GREEN, "matched")
    } else {
        (RED, "differ")
    };
    let mut lines = vec![verdict(color, columns, code, word, "")];
    lines.push(field(
        columns,
        report.copy_kind,
        &format!("{}  {}", report.volume_label, report.volume_state),
    ));
    lines.push(field(columns, "plan", &report.plan_id));
    lines.push(field(
        columns,
        "revision",
        &format!(
            "{} @ {}",
            report.repo_id,
            short_id(&report.resolved_revision)
        ),
    ));
    if report.files.is_empty() {
        lines.push(field(
            columns,
            "files",
            if report.action == "offline" {
                "not hashed"
            } else {
                "nothing sealed to hash"
            },
        ));
    }
    for file in &report.files {
        lines.push(field(
            columns,
            "file",
            &format!("{}  {}", file.path, file.status),
        ));
    }
    lines.push(field(columns, "provenance", &report.provenance));
    if let Some(bytes) = report.verified_payload_bytes {
        lines.push(field(columns, "verified payload", &human_pair(bytes)));
    }
    if let Some(allocated) = report.allocated_bytes {
        lines.push(field(columns, "allocated on disk", &human_pair(allocated)));
    }
    if let Some(free) = report.target_free_bytes {
        lines.push(field(
            columns,
            "payload fit",
            &format!("{} against {}", report.storage_fit, human_pair(free)),
        ));
        lines.push(field(columns, "runtime memory", report.memory_fit));
    }
    if report.readiness_profile == "unsupported_gguf" {
        lines.push(field(columns, "readiness profile", "unsupported (GGUF)"));
    }
    lines.push(field(columns, "offline task", report.offline_task));
    let next = if report.action == "offline" {
        "reconnect the disk or run verify-sealed --config <file> --plan <id> --volume <replica>"
    } else if report.matched {
        "this hash is one plan and not a collection custody rehash"
    } else {
        "inspect mismatched files or verify a backup with verify-sealed --volume <replica>"
    };
    lines.push(next_line(color, columns, next));
    lines.join("\n")
}

pub fn render_collection_selection(
    report: &crate::collection::CollectionSelection,
    color: bool,
    columns: usize,
) -> String {
    let word = if !report.supported {
        "unsupported"
    } else if report.matches.is_empty() {
        "none"
    } else {
        "selected"
    };
    let mut lines = vec![verdict(color, columns, YELLOW, word, "  offline")];
    if report.supported {
        if !report.name.is_empty() {
            lines.push(field(columns, "name", &report.name));
        }
        if let Some(category) = &report.category {
            lines.push(field(
                columns,
                "constraint",
                &format!("category {category}"),
            ));
        }
        if let Some(representation) = &report.representation {
            lines.push(field(
                columns,
                "constraint",
                &format!("representation {representation}"),
            ));
        }
        if let Some(source) = &report.evaluation_source {
            lines.push(field(
                columns,
                "constraint",
                &format!("evaluation_source {source}"),
            ));
        }
        if let Some(name) = &report.evaluation_name {
            lines.push(field(
                columns,
                "constraint",
                &format!("evaluation_name {name}"),
            ));
        }
        if let Some(value) = &report.evaluation_value {
            lines.push(field(
                columns,
                "constraint",
                &format!("evaluation_value {value}"),
            ));
        }
        lines.push(field(columns, "matches", &report.matches.len().to_string()));
        for entry in &report.matches {
            lines.push(field(
                columns,
                "entry",
                &format!("{}  {}  not ranked", entry.repo_id, entry.revision),
            ));
        }
    }
    lines.push(next_line(
        color,
        columns,
        if report.supported {
            "this selection keeps stored order and is not a rank"
        } else {
            "this schema is not selected"
        },
    ));
    lines.join("\n")
}

pub fn render_discovery(
    report: &crate::discover::DiscoveryReport,
    color: bool,
    columns: usize,
) -> String {
    let word = if !report.supported {
        "unsupported"
    } else if report.matches.is_empty() {
        "none"
    } else {
        "matched"
    };
    let mut lines = vec![verdict(color, columns, YELLOW, word, "  offline")];
    if report.supported {
        if let Some(date) = &report.reviewed_at {
            lines.push(field(columns, "reviewed", date));
        }
        if let Some(role) = &report.role {
            lines.push(field(columns, "constraint", &format!("role {role}")));
        }
        if let Some(status) = &report.status {
            lines.push(field(columns, "constraint", &format!("status {status}")));
        }
        if let Some(source_id) = &report.source_id {
            lines.push(field(columns, "constraint", &format!("source {source_id}")));
        }
        lines.push(field(columns, "matches", &report.matches.len().to_string()));
        if let Some(next) = &report.next_after {
            lines.push(field(columns, "next", next));
        }
        for item in &report.matches {
            lines.push(field(
                columns,
                "match",
                &format!(
                    "{}  {}  {}  not a download",
                    item.id,
                    item.roles.join(", "),
                    item.status
                ),
            ));
            for url in &item.references {
                lines.push(format!("  {}", sanitize_terminal(url)));
            }
        }
    }
    lines.push(next_line(
        color,
        columns,
        if report.supported {
            "this search is not a download or an approval"
        } else {
            "this schema is not searched"
        },
    ));
    lines.join("\n")
}

pub fn render_collection_custody(
    report: &crate::collection::CollectionCustody,
    color: bool,
    columns: usize,
) -> String {
    let word = if report.entries.iter().any(|entry| entry.custody_rows > 0) {
        "noted"
    } else {
        "none"
    };
    let mut lines = vec![verdict(color, columns, YELLOW, word, "  offline")];
    lines.push(field(columns, "name", &report.name));
    for ceiling in &report.ceilings {
        let detail = match ceiling.charged_bytes {
            Some(bytes) => {
                let fit = if ceiling.within_written_cap == Some(true) {
                    "within the written cap"
                } else {
                    "over the written cap"
                };
                format!(
                    "{}  {} bytes  charged {bytes}  {fit}",
                    ceiling.category, ceiling.bytes
                )
            }
            None => format!("{}  {} bytes  not charged", ceiling.category, ceiling.bytes),
        };
        lines.push(field(columns, "ceiling", &detail));
    }
    for entry in &report.entries {
        let measured = match entry.measured_bytes {
            Some(bytes) => format!("measured {bytes}"),
            None if entry.custody_rows == 0 => "measured not recorded".to_string(),
            None => "measured unavailable".to_string(),
        };
        let charge = if entry.charged {
            "charged"
        } else {
            "not charged"
        };
        let detail = if entry.custody_rows == 0 {
            format!(
                "{}  {}  {}  custody not recorded  {measured}  not rehashed  {charge}",
                entry.repo_id, entry.revision, entry.revision_shape
            )
        } else {
            format!(
                "{}  {}  {}  custody {}  {}  {measured}  not rehashed  {charge}",
                entry.repo_id,
                entry.revision,
                entry.revision_shape,
                entry.custody_rows,
                entry.provenances.join(", ")
            )
        };
        lines.push(field(columns, "entry", &detail));
        for plan in &entry.plans {
            let measured = match plan.measured_bytes {
                Some(bytes) => format!("measured {bytes}"),
                None => "measured unavailable".to_string(),
            };
            lines.push(field(
                columns,
                "plan",
                &format!(
                    "{}  {}  {measured}  replicas {}  not dropped",
                    plan.plan_id, plan.volume_label, plan.replica_rows
                ),
            ));
        }
        lines.push(field(
            columns,
            "dependents",
            &format!("{}  not retired", entry.dependents),
        ));
        lines.push(field(columns, "blocked", &entry.blocks.join(", ")));
    }
    lines.push(next_line(
        color,
        columns,
        "this match is not a fresh hash or a download",
    ));
    lines.join("\n")
}

pub fn render_collection_diff(
    report: &crate::collection::CollectionDiff,
    color: bool,
    columns: usize,
) -> String {
    let word = if !report.supported {
        "unsupported"
    } else if report.matches {
        "equal"
    } else {
        "differ"
    };
    let mut lines = vec![verdict(color, columns, YELLOW, word, "  offline")];
    if !report.name.is_empty() {
        lines.push(field(columns, "name", &report.name));
    }
    lines.push(field(
        columns,
        "matches",
        if !report.supported {
            "not compared"
        } else if report.matches {
            "yes"
        } else {
            "no"
        },
    ));
    if !report.changed.is_empty() {
        lines.push(field(columns, "changed", &report.changed.join(", ")));
    }
    let next = if !report.supported {
        "this schema is not compared"
    } else if report.matches {
        "this comparison is not a download"
    } else {
        "the file and the stored list disagree"
    };
    lines.push(next_line(color, columns, next));
    lines.join("\n")
}

pub fn render_collection_export(
    report: &crate::collection::CollectionExport,
    color: bool,
    columns: usize,
) -> String {
    let mut lines = vec![verdict(color, columns, YELLOW, "exported", "  offline")];
    lines.push(field(columns, "name", &report.name));
    lines.push(field(columns, "file", &display_path(&report.path)));
    lines.push(next_line(
        color,
        columns,
        "this list is not resolved or downloaded",
    ));
    lines.join("\n")
}

pub fn render_starter(report: &crate::fit::StarterReport, color: bool, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            CYAN,
            "starter list",
            &format!("  offline, dated {}", report.starter_list_date),
        ),
        field(
            columns,
            "network route",
            &format!("{} -> {}", report.network_route, report.publisher_host),
        ),
        field(
            columns,
            "host",
            &format!(
                "{}/{} ({} threads)",
                report.hardware.os,
                report.hardware.arch,
                report
                    .hardware
                    .cpu_threads
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "unknown".into())
            ),
        ),
        field(
            columns,
            "host memory",
            &report
                .hardware
                .total_memory_bytes
                .map(human_pair)
                .unwrap_or_else(|| "unknown".into()),
        ),
    ];
    if let Some(vram) = report.hardware.gpu_vram_bytes {
        lines.push(field(columns, "gpu vram", &human_pair(vram)));
    }
    if let Some(free) = report.available_disk_bytes {
        lines.push(field(columns, "disk free", &human_pair(free)));
    }
    lines.extend(wrap_words(
        &sanitize_terminal(&report.device_summary),
        columns,
    ));
    for entry in &report.entries {
        lines.push(format!(
            "\n  {}  ({})",
            sanitize_terminal(entry.repo_id),
            entry.id
        ));
        lines.push(format!(
            "    approx disk: {} ({})  min RAM: {} ({})",
            human_pair(entry.approx_disk_bytes),
            entry.disk_fit,
            human_pair(entry.min_ram_bytes),
            entry.memory_fit
        ));
        lines.push(format!(
            "    stage: {}  custody: {}  offline task: {}",
            entry.rush_stage, entry.custody_status, entry.offline_task
        ));
        lines.push(format!("    {}", sanitize_terminal(entry.summary)));
        lines.push(format!(
            "    Review: {}",
            sanitize_terminal(&entry.review_command)
        ));
    }
    lines.push(String::new());
    lines.extend(wrap_words(
        "No publisher contact, license check or transfer approval. Availability and exact sizes stay unknown until --review.",
        columns,
    ));
    lines.extend(wrap_words(report.local_folder_guidance, columns));
    lines.join("\n")
}

pub fn render_add(plan: &crate::vault::AddPreview, color: bool, columns: usize) -> String {
    let mut lines = vec![
        verdict(
            color,
            columns,
            YELLOW,
            "preview",
            "  offline, source unchecked",
        ),
        field(columns, "Hugging Face", &plan.repo_id),
        field(columns, "requested ref", &plan.requested_revision),
        field(columns, "file profile", &plan.profile),
    ];
    for path in &plan.select {
        lines.push(field(columns, "requested file", path));
    }
    lines.extend([
        field(
            columns,
            "network route",
            &format!("{} -> {}", plan.network_route, plan.publisher_host),
        ),
        field(columns, "models", &display_path(&plan.destination)),
        field(columns, "downloads", &display_path(&plan.staging)),
        field(columns, "disk free", &human_pair(plan.available_bytes)),
        field(columns, "keep free", &human_pair(plan.reserve_bytes)),
        field(
            columns,
            "storage limit",
            &human_pair(plan.storage_limit_bytes),
        ),
        field(columns, "payload size", "unknown until review"),
    ]);
    lines.extend(wrap_words(
        "No publisher contact. No transfer approved.",
        columns,
    ));
    if plan.network_route == "blocked" {
        lines.push(next_line(color, columns, "Check proxy settings."));
    } else {
        lines.extend(wrap_words(
            "Review contacts Hugging Face for metadata and terms.",
            columns,
        ));
        lines.push(next_line(color, columns, "Repeat with --review"));
    }
    lines.join("\n")
}

pub fn render_proposal(proposal: &crate::vault::Proposal, color: bool, columns: usize) -> String {
    let (code, word) = match proposal.decision {
        crate::vault::Decision::Approved => (GREEN, "approved"),
        crate::vault::Decision::Rejected => (YELLOW, "rejected"),
        crate::vault::Decision::Pending => (YELLOW, "pending"),
    };
    let repo = &proposal.review.inventory.source;
    let mut lines = vec![
        verdict(
            color,
            columns,
            code,
            word,
            &format!("  plan {}", short_id(&proposal.plan_id)),
        ),
        field(
            columns,
            "repo",
            &format!("{} @ {}", repo.repo_id, short_id(&repo.resolved_revision)),
        ),
        field(columns, "plan", &proposal.plan_id),
        field(
            columns,
            "files",
            &format!(
                "{}  {}  volume {}",
                plural(proposal.review.selected_files.len(), "file", "files"),
                human_pair(proposal.review.payload_bytes),
                proposal.review.volume_label
            ),
        ),
    ];
    lines.extend(terms_and_code_lines(
        &proposal.review.inventory.files,
        &proposal.review.terms_not_captured,
        proposal.review.inventory.tokenizer_directory.as_deref(),
        true,
        columns,
    ));
    if !proposal.review.selection.is_empty() {
        lines.push(field(
            columns,
            "kept",
            &format!("selected GGUF {}", proposal.review.selection.join(", ")),
        ));
    }
    if !proposal.policy_current {
        lines.push(field(columns, "policy", "stale (config changed)"));
    }
    let approvable = proposal.policy_current
        && proposal
            .review
            .blockers
            .iter()
            .all(|blocker| *blocker == crate::plan::Blocker::TransferBackendUnqualified);
    lines.push(
        if proposal.transfer_authorized {
            "  transfer authorized (approved)"
        } else {
            "  transfer not authorized"
        }
        .into(),
    );
    let next = match proposal.decision {
        crate::vault::Decision::Approved => "modelprepper fetch --plan <id>",
        crate::vault::Decision::Pending if approvable => {
            "modelprepper decide --config <file> --plan <id> --decision approve"
        }
        crate::vault::Decision::Pending => {
            "modelprepper decide --config <file> --plan <id> --decision reject"
        }
        crate::vault::Decision::Rejected => "modelprepper proposals list --config <file>",
    };
    lines.push(next_line(color, columns, next));
    lines.join("\n")
}

pub fn render_proposals(page: &crate::vault::ProposalPage, color: bool, columns: usize) -> String {
    let rest_owned = if page.proposals.is_empty() {
        "  reviews".to_owned()
    } else {
        format!("  {}", plural(page.proposals.len(), "review", "reviews"))
    };
    let code = if page.proposals.is_empty() {
        YELLOW
    } else {
        GREEN
    };
    let word = if page.proposals.is_empty() {
        "none"
    } else {
        "listed"
    };
    let mut lines = vec![verdict(color, columns, code, word, &rest_owned)];
    for proposal in &page.proposals {
        lines.push(field(
            columns,
            &short_id(&proposal.plan_id),
            &format!(
                "{}  {} @ {}",
                decision_name(proposal.decision),
                proposal.repo_id,
                short_id(&proposal.resolved_revision)
            ),
        ));
    }
    lines.push(next_line(
        color,
        columns,
        if page.proposals.is_empty() {
            "modelprepper propose --config <file> --repo <org/model>"
        } else {
            "modelprepper proposals show --config <file> --plan <id>"
        },
    ));
    lines.join("\n")
}

pub(crate) fn blocker_names(blockers: &[crate::plan::Blocker]) -> String {
    blockers
        .iter()
        .map(|blocker| {
            serde_json::to_value(blocker)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "blocker".into())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn render_plan(plan: &crate::plan::Plan, color: bool, columns: usize) -> String {
    let blockers = blocker_names(&plan.blockers);
    let mut lines = vec![
        verdict(color, columns, YELLOW, "preview", "  untrusted"),
        field(
            columns,
            "repo",
            &format!(
                "{} @ {}",
                plan.source.repo_id,
                short_id(&plan.source.resolved_revision)
            ),
        ),
        field(
            columns,
            "files",
            &format!(
                "{}  {}",
                plural(plan.selected_files.len(), "file", "files"),
                human_pair(plan.payload_bytes)
            ),
        ),
        field(columns, "blockers", &blockers),
    ];
    lines.extend(terms_and_code_lines(
        &plan.selected_files,
        &[],
        plan.tokenizer_directory.as_deref(),
        // A plan's selected set never holds repository code; its paths are listed
        // under excluded files instead.
        false,
        columns,
    ));
    if let Some(representation) = &plan.representation {
        lines.push(field(columns, "representation", representation));
        lines.push(field(
            columns,
            "base",
            &format!(
                "{} @ {}",
                plan.base_repo_id.as_deref().unwrap_or("not declared"),
                plan.base_revision.as_deref().unwrap_or("not established")
            ),
        ));
        if let Some(label) = &plan.quantization_label {
            lines.push(field(columns, "quantization", label));
        }
        if let Some(note) = &plan.precision_note {
            lines.push(field(columns, "precision", note));
        }
        if let Some(source) = &plan.license_evidence_source {
            lines.push(field(
                columns,
                "license evidence",
                &format!(
                    "{source} {}",
                    plan.license_id.as_deref().unwrap_or("unknown")
                ),
            ));
        }
        if !plan.gguf_candidates.is_empty() {
            let listed = plan
                .gguf_candidates
                .iter()
                .map(|candidate| {
                    format!(
                        "{} {} {}",
                        role_word(candidate.role),
                        candidate.path,
                        candidate.size_bytes
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(field(columns, "candidates", &listed));
        }
    }
    lines.push(next_line(
        color,
        columns,
        "this preview cannot authorize a transfer",
    ));
    lines.join("\n")
}

pub fn render_budget(report: &crate::budget::BudgetReport, color: bool, columns: usize) -> String {
    let word = if report.supported {
        "budget"
    } else {
        "unsupported"
    };
    let mut lines = vec![
        verdict(color, columns, YELLOW, word, "  offline"),
        field(columns, "ceiling", &report.max_stored_bytes.to_string()),
        field(columns, "reserve", &report.min_free_bytes.to_string()),
        field(columns, "workspace", report.workspace_note),
    ];
    for row in &report.rows {
        let bytes = row
            .required_bytes
            .map(|size| size.to_string())
            .unwrap_or_else(|| "unknown".into());
        let remaining = row
            .remaining_bytes
            .map(|size| size.to_string())
            .unwrap_or_else(|| "unknown".into());
        let shortfall = row
            .shortfall_bytes
            .map(|size| size.to_string())
            .unwrap_or_else(|| "unknown".into());
        let ceiling = if row.at_storage_ceiling {
            " at-ceiling"
        } else {
            ""
        };
        let headroom = match row.fits_with_reserve {
            Some(true) => " ceiling-headroom>=reserve",
            Some(false) => " ceiling-headroom<reserve",
            None => "",
        };
        lines.push(field(
            columns,
            &row.candidate,
            &format!(
                "{}  {bytes}  remaining {remaining}  shortfall {shortfall}{ceiling}{headroom}  {}",
                row.representation,
                row.blockers.join(",")
            ),
        ));
    }
    let combined_remaining = report
        .combined_remaining_bytes
        .map(|size| size.to_string())
        .unwrap_or_else(|| "unknown".into());
    let combined_shortfall = report
        .combined_shortfall_bytes
        .map(|size| size.to_string())
        .unwrap_or_else(|| "unknown".into());
    lines.push(field(
        columns,
        "combined",
        &format!(
            "{}  remaining {combined_remaining}  shortfall {combined_shortfall}  {}",
            report.combined_required_bytes,
            if report.combined_size_complete {
                "complete"
            } else {
                "incomplete"
            }
        ),
    ));
    if !report.blockers.is_empty() {
        lines.push(field(columns, "blockers", &report.blockers.join(", ")));
    }
    lines.push(next_line(
        color,
        columns,
        "this preview cannot authorize a transfer",
    ));
    lines.join("\n")
}

pub fn render_kit(report: &crate::kit::KitReport, color: bool, columns: usize) -> String {
    let word = if report.supported {
        "kit"
    } else {
        "unsupported"
    };
    let mut lines = vec![
        verdict(color, columns, YELLOW, word, "  offline"),
        field(columns, "ceiling", &report.max_stored_bytes.to_string()),
        field(columns, "workspace", report.workspace_note),
    ];
    if let Some(note) = &report.hardware_tier_note {
        lines.push(field(columns, "hardware note", note));
    }
    lines.push(field(columns, "recommendation", "none"));
    for slot in &report.slots {
        if slot.picks.is_empty() {
            lines.push(field(columns, &slot.display, "empty"));
            continue;
        }
        for pick in &slot.picks {
            let bytes = pick
                .required_bytes
                .map(|size| size.to_string())
                .unwrap_or_else(|| "unknown".into());
            let local = match pick.verified_local {
                Some(true) => "verified-local",
                Some(false) => "not-verified-local",
                None => "not-recorded",
            };
            lines.push(field(
                columns,
                &slot.display,
                &format!(
                    "{}  {}  {bytes}  {}  {}  {local}  {}",
                    pick.repo_id,
                    pick.representation,
                    pick.license_id,
                    pick.license_status,
                    pick.reasons.join(",")
                ),
            ));
        }
        lines.push(field(
            columns,
            &format!("{} attributed", slot.display),
            &slot.attributed_bytes.to_string(),
        ));
    }
    let physical_remaining = report
        .physical_remaining_bytes
        .map(|size| size.to_string())
        .unwrap_or_else(|| "unknown".into());
    let physical_shortfall = report
        .physical_shortfall_bytes
        .map(|size| size.to_string())
        .unwrap_or_else(|| "unknown".into());
    lines.push(field(
        columns,
        "physical",
        &format!(
            "{}  remaining {physical_remaining}  shortfall {physical_shortfall}  {}",
            report.physical_required_bytes,
            if report.physical_size_complete {
                "complete"
            } else {
                "incomplete"
            }
        ),
    ));
    if !report.blockers.is_empty() {
        lines.push(field(columns, "blockers", &report.blockers.join(", ")));
    }
    lines.push(next_line(
        color,
        columns,
        "this report does not choose a model or authorize a transfer",
    ));
    lines.join("\n")
}

pub fn render_readiness(report: &crate::readiness::Report, color: bool, columns: usize) -> String {
    let log_failed = report
        .evidence_log
        .as_ref()
        .is_some_and(|log| log.status != "matched");
    let code = match report.offline_readiness {
        "failed" => RED,
        "stale" if log_failed => RED,
        "load_passed" | "task_passed" => GREEN,
        _ => YELLOW,
    };
    let files = report
        .capabilities
        .iter()
        .map(|capability| {
            format!(
                "{} {} ({})",
                capability.id, capability.closure, capability.integrity
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut lines = vec![
        verdict(color, columns, code, report.offline_readiness, ""),
        field(
            columns,
            "repo",
            &format!(
                "{} @ {}",
                report.repo_id,
                short_id(&report.resolved_revision)
            ),
        ),
        field(columns, "integrity", report.integrity),
        field(
            columns,
            "bytes",
            &format!(
                "{} verified  {} unverified",
                human_pair(report.verified_bytes),
                human_pair(report.unverified_bytes)
            ),
        ),
        field(columns, "files", &files),
        field(columns, "runtime", report.runtime_retention),
        field(
            columns,
            "package",
            &format!("{} {}", report.runtime_name, report.runtime_version),
        ),
        field(columns, "rights", report.rights),
        field(columns, "disk", report.availability),
    ];
    if let Some(path) = &report.retained_runtime_path {
        lines.push(field(columns, "runtime file", path));
    }
    if let Some(sig) = report.drill_signature {
        let detail = match (
            report.drill_signature_algorithm.as_deref(),
            report.drill_post_quantum_verified,
        ) {
            (Some(alg), Some(true)) => format!("{sig} ({alg}, post-quantum)"),
            (Some(alg), _) => format!("{sig} ({alg})"),
            (None, _) => sig.to_owned(),
        };
        lines.push(field(columns, "drill sig", &detail));
    }
    const DIAGNOSTIC_LIMIT: usize = 5;
    for issue in report.diagnostics.iter().take(DIAGNOSTIC_LIMIT) {
        lines.push(field(columns, issue.scope, &issue.path));
        lines.push(field(columns, issue.reason, issue.action));
    }
    if report.diagnostics.len() > DIAGNOSTIC_LIMIT {
        lines.push(field(
            columns,
            "more",
            &format!(
                "{} more file issues. Use --json for all.",
                report.diagnostics.len() - DIAGNOSTIC_LIMIT
            ),
        ));
    }
    if let Some(log) = &report.evidence_log {
        lines.push(field(columns, "evidence log", log.status));
    }
    if let Some(drill) = &report.recorded_drill {
        lines.push(field(columns, "prior drill", &drill.capability));
        lines.push(field(
            columns,
            "tested target",
            &format!("{} / {}", drill.os, drill.arch),
        ));
        lines.push(field(
            columns,
            "execution",
            "prior record only, no run by this command",
        ));
    }
    lines.push(next_line(color, columns, &report.next));
    lines.join("\n")
}

pub fn render_runtime(report: &RuntimeInventory, color: bool, columns: usize) -> String {
    let plain = report.text();
    let mut lines: Vec<String> = plain
        .lines()
        .map(|line| clip(&sanitize_terminal(line), columns))
        .collect();
    if color && !lines.is_empty() {
        let code = if lines[0].starts_with("recorded") {
            GREEN
        } else if lines[0].starts_with("partial")
            || lines[0].starts_with("unchecked")
            || lines[0].starts_with("none")
            || lines[0].starts_with("empty")
        {
            YELLOW
        } else {
            GREEN
        };
        let word = lines[0].split_whitespace().next().unwrap_or("");
        lines[0] = verdict(
            color,
            columns,
            code,
            word,
            lines[0].strip_prefix(word).unwrap_or(""),
        );
        if let Some(last) = lines.last_mut()
            && let Some(command) = last.strip_prefix("next: ")
        {
            *last = next_line(color, columns, command);
        }
    }
    lines.join("\n")
}

pub struct ProgressLine<W: Write> {
    out: W,
    terminal: bool,
    quiet: bool,
    columns: usize,
    expected: usize,
    phase: String,
    order: Vec<String>,
    bucket: i32,
    last_paint: Option<Instant>,
    file_started: Instant,
    active: String,
    /// A terminal live line was written with a carriage return and no newline.
    open_line: bool,
}

impl ProgressLine<io::Stderr> {
    pub fn stderr(terminal: bool, quiet: bool, columns: usize, expected: usize) -> Self {
        Self::new(io::stderr(), terminal, quiet, columns, expected)
    }
}

impl<W: Write> ProgressLine<W> {
    pub fn new(out: W, terminal: bool, quiet: bool, columns: usize, expected: usize) -> Self {
        Self {
            out,
            terminal,
            quiet,
            columns,
            expected,
            phase: String::new(),
            order: Vec::new(),
            bucket: -1,
            last_paint: None,
            file_started: Instant::now(),
            active: String::new(),
            open_line: false,
        }
    }

    pub fn update(&mut self, phase: &str, path: &str, done: u64, total: u64) {
        self.render(Instant::now(), phase, path, done, total);
    }

    pub fn render(&mut self, now: Instant, phase: &str, path: &str, done: u64, total: u64) {
        if self.quiet {
            return;
        }
        if phase != self.phase {
            self.phase = phase.to_owned();
            self.order.clear();
            self.active.clear();
            self.bucket = -1;
            self.last_paint = None;
        }
        if phase == "recording" {
            let line = clip("recording  catalog", self.columns);
            self.emit_plain(&line, self.terminal);
            return;
        }
        if path != self.active {
            self.active = path.to_owned();
            self.file_started = now;
            self.bucket = -1;
            self.last_paint = None;
            if !path.is_empty() && !self.order.iter().any(|seen| seen == path) {
                self.order.push(path.to_owned());
            }
        }
        let finished = total == 0 || done >= total;
        if self.terminal {
            let due = self
                .last_paint
                .map(|then| now.saturating_duration_since(then) >= Duration::from_millis(250))
                .unwrap_or(true);
            if !finished && !due {
                return;
            }
            self.last_paint = Some(now);
            let line = self.live_line(path, done, total, now);
            let _ = write!(self.out, "\r{line}\x1b[K");
            self.open_line = true;
            if finished {
                let name = shorten_middle(file_name(path), 30);
                let result = clip(&format!("ok  {name}  {}", human_pair(total)), self.columns);
                let _ = write!(self.out, "\r{result}\x1b[K\n");
                self.open_line = false;
            }
            let _ = self.out.flush();
            return;
        }
        let bucket = done
            .saturating_mul(10)
            .checked_div(total)
            .map(|value| value.min(10) as i32)
            .unwrap_or(10);
        if bucket <= self.bucket {
            return;
        }
        self.bucket = bucket;
        let line = self.live_line(path, done, total, now);
        self.emit_plain(&line, false);
    }

    fn live_line(&self, path: &str, done: u64, total: u64, now: Instant) -> String {
        let index = self.order.iter().position(|seen| seen == path).unwrap_or(0) + 1;
        let fraction = if self.expected > 0 {
            format!("{index}/{}  ", self.expected)
        } else {
            String::new()
        };
        let percent = done
            .saturating_mul(100)
            .checked_div(total)
            .unwrap_or(100)
            .min(100);
        let elapsed = now
            .saturating_duration_since(self.file_started)
            .as_secs_f64();
        let rate = if elapsed < 0.05 {
            0
        } else {
            (done as f64 / elapsed) as u64
        };
        let left = total.saturating_sub(done);
        let eta = if rate == 0 {
            "~? s".into()
        } else {
            let secs = left as f64 / rate as f64;
            if secs < 60.0 {
                format!("~{:.0} s", secs.max(1.0))
            } else {
                format!("~{:.0} min", (secs / 60.0).max(1.0))
            }
        };
        clip(
            &format!(
                "{}  {fraction}{}  {percent}%  {} of {}  {}/s  {eta}",
                self.phase,
                shorten_middle(file_name(path), 28),
                scaled(done, 1000, &["B", "KB", "MB", "GB", "TB"]),
                scaled(total, 1000, &["B", "KB", "MB", "GB", "TB"]),
                scaled(rate, 1000, &["B", "KB", "MB", "GB", "TB"]),
            ),
            self.columns,
        )
    }

    fn emit_plain(&mut self, line: &str, cr: bool) {
        if cr {
            let _ = write!(self.out, "\r{line}\x1b[K\n");
            self.open_line = false;
        } else {
            let _ = writeln!(self.out, "{line}");
        }
        let _ = self.out.flush();
    }
}

impl<W: Write> Drop for ProgressLine<W> {
    fn drop(&mut self) {
        if !self.open_line {
            return;
        }
        self.open_line = false;
        let _ = writeln!(self.out);
        let _ = self.out.flush();
    }
}

pub(crate) fn evidence_name(status: crate::inventory::EvidenceStatus) -> &'static str {
    match status {
        crate::inventory::EvidenceStatus::Matched => "matched",
        crate::inventory::EvidenceStatus::Unreviewed => "unreviewed",
        crate::inventory::EvidenceStatus::Conflicting => "conflicting",
        crate::inventory::EvidenceStatus::NoticePresent => "notice_present",
    }
}

fn decision_name(decision: crate::vault::Decision) -> &'static str {
    match decision {
        crate::vault::Decision::Pending => "pending",
        crate::vault::Decision::Approved => "approved",
        crate::vault::Decision::Rejected => "rejected",
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_show_decimal_and_binary_units() {
        assert_eq!(human_pair(63_809_069_056), "63.8 GB (59.4 GiB)");
        assert_eq!(human_pair(5504), "5.5 KB (5.4 KiB)");
        assert_eq!(human_pair(32), "32 B (32 B)");
    }

    #[test]
    fn plain_errors_name_a_next_step_without_os_numbers() {
        let error = Error::new(
            "input_read_failed",
            "nope.toml: No such file or directory (os error 2)",
        );
        let text = error_text(&error, false, 80);
        assert!(
            text.starts_with("error: cannot read nope.toml (file not found)"),
            "{text}"
        );
        assert!(text.contains("next: modelprepper config init --output nope.toml"));
        assert!(!text.contains("os error"));
        assert!(!text.contains('\u{1b}'));
        let windows = Error::new(
            "input_read_failed",
            r"C:\missing.toml: The system cannot find the file specified. (os error 2)",
        );
        let windows_text = error_text(&windows, false, 120);
        assert!(
            windows_text.contains(r"cannot read C:\missing.toml (file not found)"),
            "{windows_text}"
        );
        assert!(
            windows_text.contains(r"next: modelprepper config init --output C:\missing.toml"),
            "{windows_text}"
        );
        assert!(!windows_text.contains("cannot read C "), "{windows_text}");
        let missing_json = Error::new(
            "input_read_failed",
            "missing.json: No such file or directory (os error 2)",
        );
        let json_err = error_text(&missing_json, false, 80);
        assert!(
            json_err.contains("check the file path and retry"),
            "{json_err}"
        );
        assert!(!json_err.contains("config init"), "{json_err}");
        let ansi_err = error_text(
            &Error::new(
                "invalid_usage",
                "\x1b[31m\u{061C}\u{200E}\u{200F}\u{202E}\u{2066}spoof\x1b[0m",
            ),
            false,
            80,
        );
        assert!(!ansi_err.contains('\x1b'), "{ansi_err}");
        assert!(!ansi_err.contains('\u{202E}'), "{ansi_err}");
        assert!(!ansi_err.contains('\u{2066}'), "{ansi_err}");
        assert_eq!(plural(1, "file", "files"), "1 file");
        assert_eq!(plural(2, "file", "files"), "2 files");
        assert_eq!(
            display_path(std::path::Path::new(r"\\?\C:\Vault\models")),
            r"C:\Vault\models"
        );
        assert_eq!(
            display_path(std::path::Path::new(r"\\?\UNC\nas\share\models")),
            r"\\nas\share\models"
        );
        let colored = error_text(&error, true, 80);
        assert!(colored.contains("\u{1b}[31merror\u{1b}[0m"));
    }

    #[test]
    fn progress_rewrites_one_terminal_line_and_stays_bounded_when_piped() {
        let mut terminal = ProgressLine::new(Vec::<u8>::new(), true, false, 40, 4);
        let start = Instant::now();
        for file in 1..=4 {
            let path = format!("model-0000{file}.safetensors");
            terminal.render(start, "verifying", &path, 0, 100);
            terminal.render(
                start + Duration::from_millis(10),
                "verifying",
                &path,
                40,
                100,
            );
            terminal.render(
                start + Duration::from_millis(300),
                "verifying",
                &path,
                100,
                100,
            );
        }
        let text = String::from_utf8(terminal.out.clone()).unwrap();
        assert_eq!(text.matches("ok  ").count(), 4, "{text}");
        assert!(text.contains('\r'), "{text}");
        for line in text.split(['\n', '\r']) {
            let visible = line.replace("\u{1b}[K", "");
            assert!(visible.chars().count() <= 40, "{visible}");
        }

        let mut piped = ProgressLine::new(Vec::<u8>::new(), false, true, 80, 1);
        piped.render(start, "verifying", "weights.bin", 50, 100);
        assert!(piped.out.is_empty());

        let mut log = ProgressLine::new(Vec::<u8>::new(), false, false, 80, 1);
        for step in 0..=100 {
            log.render(start, "copying", "weights.bin", step, 100);
        }
        log.render(start, "recording", "catalog", 1, 1);
        let log_text = String::from_utf8(log.out.clone()).unwrap();
        assert!(!log_text.contains('\r'), "{log_text}");
        assert!(log_text.contains("recording  catalog"));
        let hashing = log_text
            .lines()
            .filter(|line| !line.starts_with("recording"))
            .count();
        assert!(hashing <= 11, "{hashing}");
    }

    #[test]
    fn unfinished_terminal_progress_closes_before_the_next_line() {
        #[derive(Clone)]
        struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Shared {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0
                    .lock()
                    .expect("progress buffer")
                    .extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let buffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut line = ProgressLine::new(Shared(buffer.clone()), true, false, 80, 1);
        line.render(Instant::now(), "verifying", "weights.bin", 40, 100);
        drop(line);
        let text = String::from_utf8(buffer.lock().expect("progress buffer").clone()).unwrap();
        assert!(text.contains('\r'), "{text}");
        assert!(text.ends_with('\n'), "{text:?}");
        assert!(!text.contains("ok  "), "{text}");
    }

    #[test]
    fn status_keeps_volume_state_when_the_path_is_long() {
        let mut status = crate::vault::Status {
            payload_reads: Default::default(),
            network_route: "direct",
            schema_version: 1,
            state: "ready".into(),
            vault_id: "8397c2c3aaaaaaaaaaaaaaaaaaaaaaaa".into(),
            volumes: vec![crate::vault::VolumeStatus {
                label: "primary".into(),
                volume_id: "volume".into(),
                path: std::path::PathBuf::from(
                    r"\\?\C:\GitHub\ModelPrepper\target\docs-capture\volumes\primary\nested",
                ),
                state: "mounted",
                available_bytes: Some(463_856_467_968),
                filesystem: "ntfs".into(),
                filesystem_role: crate::vault::FilesystemRole::Baseline,
                read_only: false,
            }],
            preserved: Vec::new(),
            replicas: Vec::new(),
            upstream: Vec::new(),
            unknown_upstream_history: Vec::new(),
            protected: Vec::new(),
            source_identities: Vec::new(),
        };
        let text = render_status(&status, false, 80);
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{text}"
        );
        assert!(text.contains("  primary  mounted  "), "{text}");
        assert!(text.contains("ntfs"), "{text}");
        assert!(text.contains("path"), "{text}");
        assert!(!text.contains("...ounted"), "{text}");
        status.volumes[0].read_only = true;
        let read_only = render_status(&status, false, 80);
        assert!(read_only.contains("ntfs read-only"), "{read_only}");
        assert!(
            read_only.lines().all(|line| line.chars().count() <= 80),
            "{read_only}"
        );
        status.volumes[0].filesystem = "unmeasured".into();
        status.volumes[0].filesystem_role = crate::vault::FilesystemRole::Unmeasured;
        status.volumes[0].read_only = false;
        status.volumes[0].state = "offline";
        status.volumes[0].available_bytes = None;
        let offline = render_status(&status, false, 80);
        assert!(offline.contains("offline"), "{offline}");
        assert!(!offline.contains("unmeasured"), "{offline}");
    }

    #[test]
    fn exclusion_sample_keeps_full_paths_in_json_only() {
        let report = crate::verify::Verification {
            schema_version: 1,
            mode: "local_verification",
            ok: true,
            repo_id: "example/model".into(),
            resolved_revision: "0123456789abcdef0123456789abcdef01234567".into(),
            files: Vec::new(),
            selected: vec!["model.safetensors".into()],
            excluded: (0..500).map(|n| format!("onnx/{n}.bin")).collect(),
            template_findings: Vec::new(),
            message: String::new(),
        };
        let text = render_verification(&report, false, 80);
        assert!(text.contains("excluded 500 (showing 3)"));
        assert!(text.contains("onnx/2.bin"));
        assert!(!text.contains("onnx/3.bin"));
        assert!(!text.contains("onnx/499.bin"));
        assert_eq!(
            serde_json::to_value(&report).unwrap()["excluded"][499],
            "onnx/499.bin"
        );
    }

    #[test]
    fn compact_default_setup_keeps_the_whole_command_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let plan = crate::vault::setup(
            &home.join("config.toml"),
            Some(&home.join("vault")),
            Some("2MB"),
            Some("1MB"),
            false,
        )
        .unwrap();
        let text = render_setup(&plan, false, 50, true);
        assert!(text.lines().count() <= 15, "{text}");
        assert!(
            text.lines().all(|line| line.chars().count() <= 50),
            "{text}"
        );
        assert_eq!(
            text.lines().last(),
            Some("modelprepper setup --budget 2MB --yes")
        );
        assert!(text.contains("Transfers need approval and extra disk space."));
        assert!(text.contains("Check licenses, export controls and local law."));
    }

    #[test]
    fn receipt_uses_preserved_and_both_size_units_inside_eighty_columns() {
        let adoption = crate::vault::Adoption {
            schema_version: 1,
            status: "adopted",
            repo_id: "example/model".into(),
            resolved_revision: "0123456789abcdef0123456789abcdef01234567".into(),
            provenance: crate::vault::PROVENANCE_LOCAL_UPSTREAM,
            path: std::path::PathBuf::from("models/preserved/example/model/01234567"),
            moved: false,
            file_count: 3,
            size_bytes: 63_809_069_056,
            license_id: "apache-2.0".into(),
            excluded: vec!["README.md".into()],
            deduplicated_files: 0,
            deduplicated_bytes: 0,
        };
        let text = render_adoption(&adoption, false, 80);
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{text}"
        );
        assert!(text.starts_with("preserved"));
        assert!(text.contains("63.8 GB"));
        assert!(text.contains("59.4 GiB"));
        assert!(text.contains("SHA-256 matched upstream"));
        assert!(text.contains("apache-2.0, text kept with the copy"));
        assert!(text.contains("upstream-verified (local source)"));
        assert!(text.contains("README.md"));
        assert!(!text.contains('\u{1b}'));
        let colored = render_adoption(&adoption, true, 80);
        assert!(colored.contains("\u{1b}[32mpreserved\u{1b}[0m"));
        assert!(!colored.contains("\u{1b}[32mexample"));
        let mut moved = adoption;
        moved.moved = true;
        moved.file_count = 1;
        let moved_text = render_adoption(&moved, false, 80);
        assert!(moved_text.contains("moved"), "{moved_text}");
        assert!(moved_text.contains("1 file"), "{moved_text}");
    }

    #[test]
    fn text_renderers_cover_ready_blocked_and_unreviewed_states() {
        use crate::inventory::{
            EvidenceStatus, Inventory, LicenseEvidence, Role, Source, SourceFile,
        };
        use crate::plan::{Blocker, Plan};
        use crate::vault::{Decision, PreservedCopy, Proposal, ProposalPage, ProposalSummary};

        let source = Source {
            endpoint: "https://huggingface.co".into(),
            repo_type: "model".into(),
            repo_id: "example/model".into(),
            requested_revision: "main".into(),
            resolved_revision: "0123456789abcdef0123456789abcdef01234567".into(),
            gated: false,
            private: false,
        };
        let inventory = |status| Inventory {
            schema_version: 1,
            source: source.clone(),
            complete: true,
            layout: "transformers-safetensors-v1".into(),
            license: LicenseEvidence {
                license_id: "apache-2.0".into(),
                status,
                paths: vec!["LICENSE".into()],
            },
            files: Vec::new(),
            base: None,
            tokenizer_directory: None,
        };
        let file = SourceFile {
            path: "model.safetensors".into(),
            size_bytes: 5504,
            upstream_hash: None,
            role: Role::Weight,
            required: true,
        };
        for (color, columns) in [(false, 80), (true, 40)] {
            let created = render_config_created(std::path::Path::new("c.toml"), color, columns);
            assert!(
                created.contains("created") || created.contains("creat"),
                "{created}"
            );
            let checked = render_config_check(0, 1, color, columns);
            assert!(
                checked.contains("valid") || checked.contains("vali"),
                "{checked}"
            );
            for status in [
                EvidenceStatus::Matched,
                EvidenceStatus::Unreviewed,
                EvidenceStatus::Conflicting,
                EvidenceStatus::NoticePresent,
            ] {
                let text = render_resolution(
                    &crate::hub::Resolution {
                        schema_version: 1,
                        mode: "resolution",
                        transfer_authorized: false,
                        terms_not_captured: Vec::new(),
                        hub_repo_id: None,
                        hub_created_at: None,
                        inventory: inventory(status),
                        evidence: Vec::new(),
                    },
                    color,
                    columns,
                );
                assert!(text.contains("next:"), "{text}");
                assert!(text.contains(evidence_name(status)), "{text}");
            }
            for (ok, excluded) in [(true, Vec::new()), (false, vec!["README.md".into()])] {
                let text = render_verification(
                    &crate::verify::Verification {
                        schema_version: 1,
                        mode: "local_verification",
                        ok,
                        repo_id: source.repo_id.clone(),
                        resolved_revision: source.resolved_revision.clone(),
                        files: Vec::new(),
                        selected: vec!["model.safetensors".into()],
                        excluded,
                        template_findings: Vec::new(),
                        message: "model.safetensors hash_mismatch".into(),
                    },
                    color,
                    columns,
                );
                assert!(text.contains("next:"), "{text}");
            }
            for (decision, policy_current, lic_status) in [
                (Decision::Pending, true, EvidenceStatus::Matched),
                (Decision::Pending, false, EvidenceStatus::Unreviewed),
                (Decision::Approved, true, EvidenceStatus::Matched),
                (Decision::Rejected, true, EvidenceStatus::Matched),
            ] {
                let text = render_proposal(
                    &Proposal {
                        schema_version: 1,
                        plan_id: "0123456789abcdef".into(),
                        decision,
                        created_at: 0,
                        observed_available_bytes: 1,
                        decided_at: None,
                        policy_current,
                        transfer_authorized: false,
                        review: crate::vault::SourceReview {
                            schema_version: 1,
                            domain: "modelprepper.source-review.v1".into(),
                            vault_id: "vault".into(),
                            volume_id: "volume".into(),
                            volume_label: "primary".into(),
                            policy_digest: "abc".into(),
                            inventory: inventory(lic_status),
                            evidence: Vec::new(),
                            terms_not_captured: Vec::new(),
                            selected_files: vec![file.clone()],
                            excluded_files: Vec::new(),
                            payload_bytes: 5504,
                            min_free_bytes: 1,
                            workspace_bytes: None,
                            blockers: vec![Blocker::LocalInventoryUntrusted],
                            files_profile: None,
                            selection: Vec::new(),
                        },
                    },
                    color,
                    columns,
                );
                assert!(text.contains("next:"), "{text}");
            }
            for proposals in [
                Vec::new(),
                vec![ProposalSummary {
                    plan_id: "0123456789abcdef".into(),
                    repo_id: source.repo_id.clone(),
                    resolved_revision: source.resolved_revision.clone(),
                    payload_bytes: 5504,
                    decision: Decision::Pending,
                    policy_current: true,
                    blocker_count: 1,
                }],
            ] {
                let text = render_proposals(
                    &ProposalPage {
                        schema_version: 1,
                        proposals,
                        next_after: None,
                    },
                    color,
                    columns,
                );
                assert!(text.contains("next:"), "{text}");
            }
            let preview = render_plan(
                &Plan {
                    schema_version: 1,
                    plan_id: "plan".into(),
                    policy_digest: "abc".into(),
                    mode: "offline_preview",
                    transfer_authorized: false,
                    source: source.clone(),
                    volume_label: "primary".into(),
                    volume_path: std::path::PathBuf::from("models"),
                    selected_files: vec![file.clone()],
                    excluded_files: Vec::new(),
                    payload_bytes: 5504,
                    min_free_bytes: 1,
                    available_bytes: 2,
                    workspace_bytes: None,
                    blockers: vec![
                        Blocker::LocalInventoryUntrusted,
                        Blocker::LicenseNeedsReview,
                    ],
                    representation: None,
                    base_repo_id: None,
                    base_revision: None,
                    quantization_label: None,
                    precision_note: None,
                    license_evidence_source: None,
                    license_id: None,
                    gguf_candidates: Vec::new(),
                    tokenizer_directory: None,
                },
                color,
                columns,
            );
            assert!(
                preview.contains("preview") || preview.contains("prev"),
                "{preview}"
            );
        }

        let mut blocked = crate::vault::Status {
            payload_reads: Default::default(),
            network_route: "direct",
            schema_version: 1,
            state: "blocked".into(),
            vault_id: "vault-id-long-enough".into(),
            volumes: vec![crate::vault::VolumeStatus {
                label: "primary".into(),
                volume_id: "volume".into(),
                path: std::path::PathBuf::from(r"\\?\C:\very\long\path\that\must\stay\readable"),
                state: "offline",
                available_bytes: None,
                filesystem: "unmeasured".into(),
                filesystem_role: crate::vault::FilesystemRole::Unmeasured,
                read_only: false,
            }],
            preserved: vec![PreservedCopy {
                plan_id: "aa".repeat(32),
                repo_id: "example/model".into(),
                resolved_revision: source.resolved_revision.clone(),
                provenance: crate::vault::PROVENANCE_LOCAL_UPSTREAM.into(),
                volume_label: "primary".into(),
            }],
            replicas: Vec::new(),
            upstream: Vec::new(),
            unknown_upstream_history: Vec::new(),
            protected: Vec::new(),
            source_identities: Vec::new(),
        };
        let blocked_text = render_status(&blocked, true, 40);
        assert!(blocked_text.contains("offline"), "{blocked_text}");
        assert!(blocked_text.contains("preserved"), "{blocked_text}");
        assert!(
            blocked_text.lines().all(|line| line
                .replace("\u{1b}[33m", "")
                .replace("\u{1b}[0m", "")
                .chars()
                .count()
                <= 40
                || line.contains('\u{1b}')),
            "{blocked_text}"
        );

        blocked.state = "ready".into();
        let attention_text = render_status(&blocked, true, 80);
        assert!(attention_text.contains("attention"), "{attention_text}");
        blocked.volumes[0].state = "identity_mismatch";
        let mismatch_text = render_status(&blocked, true, 80);
        assert!(mismatch_text.contains("mismatch"), "{mismatch_text}");
        assert!(mismatch_text.contains("\u{1b}[31mmismatch\u{1b}[0m"));
        assert!(!mismatch_text.contains(r"\\?\"));

        let mut sealed_offline = crate::vault::SealedVerification {
            bundle_path: None,
            provenance: "fixture".into(),
            verified_payload_bytes: None,
            allocated_bytes: None,
            target_free_bytes: None,
            storage_fit: "unknown",
            memory_fit: "unknown",
            readiness_profile: "not_checked",
            offline_task: "untested",
            schema_version: 1,
            action: "offline",
            copy_kind: "custody",
            plan_id: "aa".repeat(32),
            repo_id: "example/model".into(),
            resolved_revision: source.resolved_revision.clone(),
            volume_label: "primary".into(),
            volume_state: "offline",
            matched: false,
            files: Vec::new(),
            network_contact: false,
            transfer_authorized: false,
            vault_mutated: false,
            downloads_started: false,
            workspace_bytes: None,
        };
        let off_text = render_sealed(&sealed_offline, true, 80);
        assert!(!off_text.contains("offline  offline"), "{off_text}");
        assert!(off_text.contains("--volume <replica>"), "{off_text}");
        sealed_offline.action = "verified";
        sealed_offline.volume_state = "mounted";
        let differ_text = render_sealed(&sealed_offline, true, 80);
        assert!(
            differ_text.contains("\u{1b}[31mdiffer\u{1b}[0m"),
            "{differ_text}"
        );

        let mut sched_report = crate::schedule::ScheduleReport {
            schema_version: 1,
            action: "removed".into(),
            host: crate::schedule::Host::Systemd,
            command: Vec::new(),
            config: String::new(),
            stage: String::new(),
            working_directory: String::new(),
            timezone: String::new(),
            frequency: crate::schedule::Frequency::Weekly,
            download_window_utc: String::new(),
            watch_count: 0,
            window_advice: String::new(),
            calendar: String::new(),
            process_limit: String::new(),
            preview: String::new(),
            files: Vec::new(),
            enable: Vec::new(),
            remove: Vec::new(),
            transfer_authorized: false,
            workspace_bytes: None,
        };
        assert!(render_schedule(&sched_report, true, 80).contains("schedule preview"));
        sched_report.action = "absent".into();
        assert!(render_schedule(&sched_report, true, 80).contains("absent"));

        let mut runtime = crate::runtime::RuntimeInventory {
            schema_version: 2,
            summary: "1 local models, 0 fully recorded".into(),
            message: "store note".into(),
            note: "historical byte identity".into(),
            models: vec![crate::runtime::RuntimeModel {
                name: "library/demo:latest".into(),
                store: std::path::PathBuf::from("store"),
                size_bytes: 32,
                digests: vec!["ab".into()],
                format: "gguf".into(),
                quantization: None,
                license_layer: false,
                template_layer: false,
                preserved: Some(false),
                coverage: "partially_recorded".into(),
                matched_digests: 1,
                total_digests: 2,
                missing_roles: vec!["weights".into(), "license".into()],
                components: Vec::new(),
            }],
        };
        let partial = render_runtime(&runtime, true, 80);
        assert!(partial.contains("partial"), "{partial}");
        assert!(partial.contains("missing weights, license"), "{partial}");
        runtime.models.clear();
        assert!(render_runtime(&runtime, false, 80).starts_with("empty"));
        runtime.models.push(crate::runtime::RuntimeModel {
            name: "library/\x1b[31mspoof:latest".into(),
            coverage: "not_checked".into(),
            preserved: None,
            missing_roles: Vec::new(),
            ..runtime_model()
        });
        let unchecked = render_runtime(&runtime, false, 80);
        assert!(unchecked.contains("unchecked"), "{unchecked}");
        assert!(!unchecked.contains('\x1b'), "{unchecked}");
        assert!(render_runtime(&runtime, true, 80).contains("unchecked"));

        for code in [
            "config_write_failed",
            "overlapping_vault_paths",
            "invalid_config",
            "invalid_usage",
            "license_needs_review",
            "proposal_not_approved",
            "proposal_rejected",
            "volume_unavailable",
            "vault_not_ready",
            "repository_not_found_or_private",
            "revision_not_found",
            "path_not_found",
            "evidence_mismatch",
            "destination_conflict",
            "source_remove_failed",
            "selection_changed",
            "invalid_recipe",
            "unsupported_profile",
            "unsupported_source",
            "unsupported_schema",
            "invalid_budget",
            "invalid_kit",
            "invalid_collection",
            "invalid_selection",
            "invalid_discovery",
            "invalid_plan",
            "plan_not_stored",
            "output_exists",
            "export_failed",
            "collection_not_stored",
            "vault_not_initialized",
            "filesystem_read_only",
            "filesystem_unreadable",
            "unsupported_filesystem",
            "unsupported_catalog_filesystem",
            "unsupported_staging_filesystem",
            "schedule_preview_mismatch",
            "schedule_install_failed",
            "schedule_remove_failed",
            "schedule_unreadable",
            "storage_ceiling_reached",
            "insufficient_space",
            "period_budget_exhausted",
            "grant_dropped",
            "grant_not_recorded",
            "grant_blocked",
            "directory_not_empty",
            "volume_configuration_changed",
            "volume_identity_missing",
            "unsafe_vault_path",
            "proposal_not_found",
            "stale_policy",
            "decision_conflict",
            "access_restricted",
            "replica_same_volume",
            "unknown_volume",
            "not_sealed",
            "revision_not_sealed",
            "unsupported_catalog_schema",
            "hash_mismatch",
            "size_mismatch",
            "invalid_repo",
            "invalid_revision",
            "empty_revision",
            "source_unavailable",
            "source_status",
            "source_read_failed",
            "release_not_found",
            "release_unavailable",
            "release_asset_unavailable",
            "invalid_version",
            "unsupported_platform",
            "revision_outside_bounds",
            "already_preserved",
            "config_not_found",
            "unknown_setting",
            "invalid_size",
            "writer_busy",
            "confirmation_required",
            "no_stable_release",
            "prerelease_rejected",
            "checksum_mismatch",
            "checksums_invalid",
            "checksums_unavailable",
            "archive_invalid",
            "archive_too_large",
            "version_mismatch",
            "symlink_rejected",
            "untrusted_url",
            "unexpected_encoding",
            "invalid_redirect",
            "redirect_limit",
            "unsupported_policy",
            "invalid_output",
            "replica_not_recorded",
            "invalid_inventory",
            "input_too_large",
            "invalid_encoding",
            "invalid_range",
            "invalid_checkpoint",
            "missing_evidence_digest",
            "unsafe_staging_path",
            "staging_directory_not_owned",
        ] {
            let text = error_text(&Error::new(code, "details"), false, 80);
            assert!(text.starts_with("error:"), "{code}: {text}");
            assert!(text.contains("next:"), "{code}: {text}");
        }
        let narrow = error_text(&Error::new("invalid_usage", "nope"), false, 3);
        assert!(
            narrow.lines().all(|line| line.chars().count() <= 3),
            "{narrow}"
        );
        let usage = clap_text("error: unexpected argument\nrest", true, 80);
        assert!(usage.contains("unexpected argument"), "{usage}");
        assert!(clap_text(" \n", false, 80).contains("invalid arguments"));

        let start = Instant::now();
        let mut quiet = ProgressLine::new(Vec::<u8>::new(), true, true, 80, 1);
        quiet.render(start, "verifying", "a", 1, 2);
        assert!(quiet.out.is_empty());
        let mut log = ProgressLine::new(Vec::<u8>::new(), false, false, 20, 0);
        log.render(start, "verifying", "weights.bin", 0, 0);
        log.render(start + Duration::from_secs(1), "copying", "big.bin", 1, 121);
        log.render(
            start + Duration::from_secs(2),
            "copying",
            "big.bin",
            50,
            100,
        );
        let mut terminal = ProgressLine::new(Vec::<u8>::new(), true, false, 80, 1);
        terminal.render(start, "recording", "catalog", 1, 1);
        let shown = String::from_utf8(terminal.out.clone()).unwrap();
        assert!(shown.contains("recording  catalog"), "{shown}");
        assert!(shown.contains('\r'), "{shown}");
    }

    fn runtime_model() -> crate::runtime::RuntimeModel {
        crate::runtime::RuntimeModel {
            name: "library/demo:latest".into(),
            store: std::path::PathBuf::from("store"),
            size_bytes: 32,
            digests: Vec::new(),
            format: "gguf".into(),
            quantization: Some("q4_0".into()),
            license_layer: true,
            template_layer: true,
            preserved: None,
            coverage: "not_checked".into(),
            matched_digests: 0,
            total_digests: 1,
            missing_roles: Vec::new(),
            components: Vec::new(),
        }
    }

    #[test]
    fn progress_line_runtime_color_and_error_advice_cover_all_modes() {
        let start = Instant::now();

        // Quiet ProgressLine suppresses output completely.
        let mut quiet_buf = Vec::new();
        {
            let mut quiet = ProgressLine::new(&mut quiet_buf, false, true, 80, 1);
            quiet.render(start, "verifying", "a.bin", 5, 10);
        }
        assert!(quiet_buf.is_empty());

        // Interactive terminal throttles <250ms, renders rate/ETA (both s and min), and flushes newline on Drop.
        let mut tty_buf = Vec::new();
        {
            let mut tty = ProgressLine::new(&mut tty_buf, true, false, 80, 0);
            tty.render(start, "copying", "weights.bin", 10, 10_000_000);
            // Throttled < 250ms: should not emit another frame.
            tty.render(
                start + Duration::from_millis(50),
                "copying",
                "weights.bin",
                20,
                10_000_000,
            );
            // > 250ms, large remaining => "~min" ETA.
            tty.render(
                start + Duration::from_secs(1),
                "copying",
                "weights.bin",
                100,
                10_000_000,
            );
            // Faster rate => "~s" ETA, left open until Drop.
            tty.render(
                start + Duration::from_secs(2),
                "copying",
                "weights.bin",
                5_000_000,
                10_000_000,
            );
        }
        let tty_out = String::from_utf8(tty_buf).unwrap();
        assert!(tty_out.contains("min"));
        assert!(tty_out.ends_with('\n'));

        // Non-terminal emits recording cleanly without CR and skips duplicate decile buckets.
        let mut plain = ProgressLine::new(Vec::<u8>::new(), false, false, 80, 1);
        plain.render(start, "recording", "catalog", 1, 1);
        plain.render(start, "hashing", "a.bin", 1, 100);
        plain.render(start, "hashing", "a.bin", 2, 100);
        let plain_out = String::from_utf8(plain.out.clone()).unwrap();
        assert!(plain_out.contains("recording  catalog\n"));

        // Colorized runtime_inventory renders each coverage status cleanly.
        for cov in [
            "all_components_recorded",
            "partially_recorded",
            "none_recorded",
            "not_checked",
        ] {
            let mut m = runtime_model();
            m.coverage = cov.into();
            let inv = crate::runtime::RuntimeInventory {
                schema_version: 1,
                models: vec![m],
                summary: "summary".into(),
                message: String::new(),
                note: String::new(),
            };
            let out = render_runtime(&inv, true, 80);
            assert!(!out.is_empty(), "{cov}");
        }

        // friendly() and next_for() cover missing TOML vs non-TOML and typed config/recipe errors.
        let missing_toml = Error::new("input_read_failed", "C:\\x\\custom.toml: os error 2");
        assert!(friendly(&missing_toml).contains("custom.toml"));
        assert!(next_for(&missing_toml).contains("custom.toml"));
        let missing_empty = Error::new("input_read_failed", ": no such file");
        assert!(next_for(&missing_empty).contains("config.toml"));
        let missing_other = Error::new("input_read_failed", "foo.json: cannot find the file");
        assert!(next_for(&missing_other).contains("retry"));
        for code in [
            "config_write_failed",
            "overlapping_vault_paths",
            "invalid_config",
            "invalid_recipe",
            "unsupported_profile",
            "unsupported_source",
            "unsupported_schema",
            "invalid_usage",
            "invalid_budget",
            "invalid_kit",
            "invalid_collection",
            "invalid_selection",
            "invalid_discovery",
            "invalid_plan",
            "output_exists",
            "export_failed",
            "collection_not_stored",
            "vault_not_initialized",
            "license_needs_review",
            "proposal_not_approved",
            "invalid_proposal",
            "volume_unavailable",
            "filesystem_read_only",
            "unsupported_filesystem",
            "unsupported_catalog_filesystem",
            "unsupported_staging_filesystem",
            "schedule_preview_mismatch",
            "schedule_install_failed",
            "schedule_remove_failed",
            "schedule_not_installed",
            "schedule_pause_failed",
            "schedule_unreadable",
            "vault_not_ready",
            "repository_not_found_or_private",
            "revision_not_found",
            "path_not_found",
            "evidence_mismatch",
            "destination_conflict",
            "source_remove_failed",
            "storage_ceiling_reached",
            "period_budget_exhausted",
            "grant_dropped",
            "grant_blocked",
            "config_not_found",
            "unknown_setting",
            "already_preserved",
            "revision_outside_bounds",
            "directory_not_empty",
            "volume_configuration_changed",
        ] {
            assert!(!next_for(&Error::new(code, "msg")).is_empty(), "{code}");
        }

        // render_update covers all status tones, prerelease tag/non-tag, and optional fields.
        for (status, prerelease, target_tag) in [
            ("updated", false, None),
            ("update_available", true, Some("v0.22.0".into())),
            ("update_available", true, None),
            ("update_available", false, None),
            ("cancelled", false, None),
            ("source_checkout", false, None),
        ] {
            let report = crate::update::UpdateReport {
                schema_version: 1,
                status,
                current_version: "0.21.0".into(),
                target_version: Some("0.22.0".into()),
                target_tag,
                release_url: Some("https://example.org/r".into()),
                asset_name: Some("mp.tar.gz".into()),
                sha256: Some("a".repeat(64)),
                sha512: Some("b".repeat(128)),
                update_available: status == "update_available",
                updated: status == "updated",
                prerelease,
                network_contact: true,
                installed_path: None,
                guidance: Some("verify".into()),
            };
            assert!(!render_update(&report, true, 80).is_empty(), "{status}");
        }
    }

    #[test]
    fn render_plan_budget_and_kit_cover_optional_and_unsupported_fields() {
        use crate::inventory::{Role, Source};
        use crate::plan::Plan;
        let plan = Plan {
            schema_version: 1,
            plan_id: "plan-gguf".into(),
            policy_digest: "abc".into(),
            mode: "offline_preview",
            transfer_authorized: false,
            source: Source {
                endpoint: "https://huggingface.co".into(),
                repo_type: "model".into(),
                repo_id: "org/model-gguf".into(),
                requested_revision: "main".into(),
                resolved_revision: "0".repeat(40),
                gated: false,
                private: false,
            },
            volume_label: "primary".into(),
            volume_path: std::path::PathBuf::from("models"),
            selected_files: Vec::new(),
            excluded_files: Vec::new(),
            payload_bytes: 4096,
            min_free_bytes: 1024,
            available_bytes: 8192,
            workspace_bytes: None,
            blockers: Vec::new(),
            representation: Some("gguf".into()),
            base_repo_id: Some("org/base".into()),
            base_revision: Some("0".repeat(40)),
            quantization_label: Some("Q4_K_M".into()),
            precision_note: Some("4-bit".into()),
            license_evidence_source: Some("repo".into()),
            license_id: Some("MIT".into()),
            gguf_candidates: vec![crate::plan::GgufCandidate {
                path: "model-q4.gguf".into(),
                size_bytes: 4096,
                role: Role::Weight,
                quantization_label: "Q4_K_M".into(),
                split_index: None,
                split_count: None,
            }],
            tokenizer_directory: None,
        };
        let plan_text = render_plan(&plan, false, 200);
        assert!(plan_text.contains("representation"));
        assert!(plan_text.contains("Q4_K_M"));
        assert!(plan_text.contains("4-bit"));
        assert!(plan_text.contains("MIT"));
        assert!(plan_text.contains("model-q4.gguf"));

        let budget = crate::budget::BudgetReport {
            schema_version: 1,
            mode: "budget",
            transfer_authorized: false,
            rewritten: false,
            supported: false,
            max_stored_bytes: 1000,
            min_free_bytes: 100,
            workspace_bytes: None,
            workspace_note: crate::budget::WORKSPACE_NOTE,
            rows: vec![
                crate::budget::BudgetRow {
                    candidate: "a".into(),
                    representation: "gguf".into(),
                    identity: "id-a".into(),
                    required_bytes: Some(1000),
                    size_known: true,
                    remaining_bytes: Some(0),
                    shortfall_bytes: Some(0),
                    at_storage_ceiling: true,
                    fits_with_reserve: Some(false),
                    blockers: vec!["over".into()],
                },
                crate::budget::BudgetRow {
                    candidate: "b".into(),
                    representation: "gguf".into(),
                    identity: "id-b".into(),
                    required_bytes: None,
                    size_known: false,
                    remaining_bytes: None,
                    shortfall_bytes: None,
                    at_storage_ceiling: false,
                    fits_with_reserve: None,
                    blockers: Vec::new(),
                },
                crate::budget::BudgetRow {
                    candidate: "c".into(),
                    representation: "gguf".into(),
                    identity: "id-c".into(),
                    required_bytes: Some(100),
                    size_known: true,
                    remaining_bytes: Some(900),
                    shortfall_bytes: None,
                    at_storage_ceiling: false,
                    fits_with_reserve: Some(true),
                    blockers: Vec::new(),
                },
            ],
            combined_required_bytes: 1100,
            combined_size_complete: false,
            combined_remaining_bytes: None,
            combined_shortfall_bytes: Some(100),
            blockers: vec!["exceeds_ceiling".into()],
        };
        let budget_text = render_budget(&budget, false, 200);
        assert!(budget_text.contains("unsupported"));
        assert!(budget_text.contains("incomplete"));
        assert!(budget_text.contains("exceeds_ceiling"));
        assert!(budget_text.contains("at-ceiling"));
        assert!(budget_text.contains("ceiling-headroom<reserve"));
        assert!(budget_text.contains("ceiling-headroom>=reserve"));

        let kit = crate::kit::KitReport {
            schema_version: 1,
            mode: "kit",
            transfer_authorized: false,
            network_contact: false,
            vault_mutated: false,
            rewritten: false,
            supported: false,
            hardware_tier_note: Some("tier".into()),
            max_stored_bytes: 1000,
            min_free_bytes: 100,
            workspace_bytes: None,
            workspace_note: crate::budget::WORKSPACE_NOTE,
            slots: vec![
                crate::kit::SlotReport {
                    id: "text".into(),
                    display: "text/chat".into(),
                    known: true,
                    picks: Vec::new(),
                    attributed_bytes: 0,
                    attributed_complete: true,
                },
                crate::kit::SlotReport {
                    id: "coding".into(),
                    display: "coding".into(),
                    known: true,
                    picks: vec![
                        crate::kit::PickReport {
                            repo_id: "org/a".into(),
                            revision: "0".repeat(40),
                            representation: "gguf".into(),
                            note: String::new(),
                            layout: "single".into(),
                            license_id: "MIT".into(),
                            license_status: "matched".into(),
                            required_bytes: Some(500),
                            size_known: true,
                            verified_local: Some(true),
                            reasons: vec!["local".into()],
                        },
                        crate::kit::PickReport {
                            repo_id: "org/b".into(),
                            revision: "0".repeat(40),
                            representation: "gguf".into(),
                            note: String::new(),
                            layout: "single".into(),
                            license_id: "Apache-2.0".into(),
                            license_status: "unreviewed".into(),
                            required_bytes: None,
                            size_known: false,
                            verified_local: Some(false),
                            reasons: Vec::new(),
                        },
                        crate::kit::PickReport {
                            repo_id: "org/c".into(),
                            revision: "0".repeat(40),
                            representation: "gguf".into(),
                            note: String::new(),
                            layout: "single".into(),
                            license_id: "MIT".into(),
                            license_status: "matched".into(),
                            required_bytes: Some(100),
                            size_known: true,
                            verified_local: None,
                            reasons: Vec::new(),
                        },
                    ],
                    attributed_bytes: 500,
                    attributed_complete: false,
                },
            ],
            physical_required_bytes: 500,
            physical_size_complete: false,
            physical_remaining_bytes: Some(500),
            physical_shortfall_bytes: None,
            blockers: vec!["unsupported_slot".into()],
        };
        let kit_text = render_kit(&kit, false, 200);
        assert!(kit_text.contains("unsupported"));
        assert!(kit_text.contains("tier"));
        assert!(kit_text.contains("empty"));
        assert!(kit_text.contains("verified-local"));
        assert!(kit_text.contains("not-verified-local"));
        assert!(kit_text.contains("not-recorded"));
        assert!(kit_text.contains("incomplete"));
        assert!(kit_text.contains("unsupported_slot"));

        let diags: Vec<crate::readiness::FileDiagnostic> = (0..6)
            .map(|i| crate::readiness::FileDiagnostic {
                scope: "model",
                path: format!("f{i}.bin"),
                capability: None,
                need: crate::readiness::Need::Required,
                reason: "missing",
                action: "restore",
            })
            .collect();
        let stale_report = crate::readiness::Report {
            schema_version: 1,
            mode: "preflight",
            recipe_digest: "0".repeat(64),
            profile: "selected-gguf-v1".into(),
            repo_id: "org/m".into(),
            resolved_revision: "0".repeat(40),
            transfer_authorized: false,
            network_contact: false,
            executed: false,
            vault_mutated: false,
            integrity: "mismatch",
            provenance: "local",
            rights: "unreviewed",
            availability: "mounted",
            environment: "ok",
            runtime_name: "llama.cpp".into(),
            runtime_version: "b1".into(),
            retained_runtime_path: Some("bin/llama".into()),
            runtime_retention: "retained",
            hashed_files: 1,
            unverified_files: 0,
            verified_bytes: 10,
            unverified_bytes: 0,
            recorded_drill: None,
            drill_signature: None,
            drill_signature_algorithm: None,
            drill_post_quantum_verified: None,
            drill_historical_signatures: None,
            evidence_log: Some(crate::readiness::EvidenceLog {
                status: "mismatch",
                sha256: None,
            }),
            offline_readiness: "stale",
            capabilities: Vec::new(),
            diagnostics: diags,
            next: "check log".into(),
        };
        let stale_text = render_readiness(&stale_report, true, 120);
        assert!(stale_text.contains("stale"));
        assert!(stale_text.contains("1 more file issues"));
        assert!(stale_text.contains("evidence log"));
        let passed_report = crate::readiness::Report {
            offline_readiness: "task_passed",
            evidence_log: Some(crate::readiness::EvidenceLog {
                status: "matched",
                sha256: Some("a".repeat(64)),
            }),
            ..stale_report
        };
        assert!(render_readiness(&passed_report, true, 120).contains("task_passed"));
        let bad_sig = crate::vault::BundleSignatureVerifyReport {
            schema_version: 1,
            ok: false,
            status: "invalid",
            algorithm: "ed25519".into(),
            key_id: "2".repeat(64),
            post_quantum_verified: false,
            classical_only: true,
            policy: "allow-legacy",
            historical_count: 0,
            historical_verified_count: 0,
            trust_anchor_matched: None,
            bundle_dir: std::path::PathBuf::from("b"),
            bundle_id: "abc".into(),
            bundle_sha256: "0".repeat(64),
            public_key_hex: "1".repeat(64),
            signed_at_unix: 1,
            expected_key_matched: Some(false),
            license_verified: false,
            network_contact: false,
            vault_mutated: false,
            transfer_authorized: false,
        };
        assert!(render_bundle_verify_sig(&bad_sig, 80).contains("invalid"));
    }
}
