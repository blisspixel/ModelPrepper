//! A single owner-authorized collection pass. No persistent blanket grant.
mod discovery;
mod inbox;
mod store;
use super::{Catalog, Decision, db, grant, open_catalog, restore, review, watch};
use crate::{
    Config, Error, Result,
    config::{FileChoice, SAFETENSORS_PROFILE, SELECTED_GGUF_PROFILE},
    inventory::{EvidenceStatus, Role},
    plan::Blocker,
    validation::{normalize_repo, validate_revision},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    schema_version: u32,
    max_models: usize,
    max_model_bytes: u64,
    max_run_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transfer_slice_seconds: Option<u64>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    models: Vec<Model>,
    #[serde(default)]
    publishers: Vec<Publisher>,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
struct Model {
    repo: String,
    revision: Option<String>,
    select: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Publisher {
    author: String,
    prefix: String,
    tasks: Vec<String>,
    limit: u32,
}

fn invalid() -> Error {
    Error::new(
        "invalid_usage",
        "Check keep preferences, model and publisher names, positive limits and schema version 1.",
    )
}

impl Model {
    fn choice(&self) -> FileChoice {
        FileChoice {
            profile: Some(
                if self.select.is_some() {
                    SELECTED_GGUF_PROFILE
                } else {
                    SAFETENSORS_PROFILE
                }
                .into(),
            ),
            select: self.select.clone().into_iter().collect(),
        }
    }
}

impl Publisher {
    fn matches(&self, lead: &discovery::Lead) -> bool {
        lead.repo
            .split_once('/')
            .is_some_and(|(owner, name)| owner == self.author && name.starts_with(&self.prefix))
            && lead
                .task
                .as_ref()
                .is_some_and(|task| self.tasks.contains(task))
    }
}

impl Preferences {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).map_err(|_| invalid())
    }
    pub(crate) fn one(repo: String, revision: Option<String>, select: Option<String>) -> Self {
        Self {
            schema_version: 1,
            max_models: 1,
            max_model_bytes: u64::MAX,
            max_run_bytes: u64::MAX,
            transfer_slice_seconds: None,
            exclude: vec![],
            models: vec![Model {
                repo,
                revision,
                select,
            }],
            publishers: vec![],
        }
    }
    fn validate(&mut self, cfg: &Config, queued: bool) -> Result<()> {
        // A moving branch or a rotating discovery window can strand a paused pin.
        if let Some(seconds) = self.transfer_slice_seconds
            && (seconds == 0
                || (!queued && !self.publishers.is_empty())
                || self.models.iter().any(|m| {
                    !m.revision
                        .as_deref()
                        .is_some_and(|r| crate::validation::validate_hex(r, 40).is_ok())
                }))
        {
            return Err(Error::new(
                "invalid_usage",
                "Use a positive transfer slice with an inbox or an explicit list pinned to 40 lowercase hex digits.",
            ));
        }
        if self.schema_version != 1
            || !(1..=128).contains(&self.max_models)
            || self.max_model_bytes == 0
            || self.max_run_bytes == 0
            || self.models.len() > 128
            || self.publishers.len() > 16
            || self.exclude.len() > 256
            || (self.models.is_empty() && self.publishers.is_empty())
        {
            return Err(invalid());
        }
        for name in &mut self.exclude {
            *name = normalize_repo(name)?;
        }
        for model in &mut self.models {
            model.repo = normalize_repo(&model.repo)?;
            validate_revision(model.revision.as_deref().unwrap_or("main"))?;
            cfg.check_file_choice(&model.choice())?;
        }
        for p in &self.publishers {
            let scope = format!("{}/{}x", p.author, p.prefix);
            if normalize_repo(&scope)? != scope
                || p.prefix.is_empty()
                || !(1..=25).contains(&p.limit)
                || !(1..=16).contains(&p.tasks.len())
                || p.tasks.iter().any(|t| {
                    t.is_empty()
                        || t.len() > 64
                        || !t
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b == b'-' || b.is_ascii_digit())
                })
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    pub(crate) ok: bool,
    apply: bool,
    network_contact: bool,
    preferences: Preferences,
    results: Vec<Entry>,
    sealed_bytes: u64,
    sealed_models: usize,
    attempted_bytes: u64,
    attempted_models: usize,
    transfer_slice_reached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    inbox: Option<inbox::Summary>,
    workspace_bytes: Option<u64>,
}
#[derive(Serialize)]
struct Entry {
    repo: String,
    revision: Option<String>,
    plan_id: Option<String>,
    outcome: &'static str,
    payload_bytes: Option<u64>,
    protection_recorded: bool,
    protection_sidecar_synced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    staged_bytes: Option<u64>,
    error: Option<Error>,
    blockers: Vec<Blocker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_review: Option<BlockedReview>,
}

#[derive(Serialize)]
struct BlockedReview {
    license_status: EvidenceStatus,
    missing_roles: Vec<Role>,
    uncaptured_terms: usize,
    policy_current: bool,
}

impl BlockedReview {
    fn from_proposal(p: &review::Proposal) -> Self {
        let review = &p.review;
        Self {
            license_status: review.inventory.license.status,
            missing_roles: if review.blockers.contains(&Blocker::MissingRequiredRole) {
                crate::plan::missing_roles(&review.selected_files, !review.selection.is_empty())
            } else {
                vec![]
            },
            uncaptured_terms: review.terms_not_captured.len(),
            policy_current: p.policy_current,
        }
    }
}
impl Entry {
    fn new(repo: String) -> Self {
        Self {
            repo,
            revision: None,
            plan_id: None,
            outcome: "skipped",
            payload_bytes: None,
            protection_recorded: false,
            protection_sidecar_synced: false,
            staged_bytes: None,
            error: None,
            blockers: vec![],
            blocked_review: None,
        }
    }
}

impl Report {
    pub(crate) fn render(&self) -> String {
        let mut lines = vec![format!(
            "Keep  {}  {} models sealed, {} bytes",
            if self.apply {
                "applied"
            } else {
                "offline preview"
            },
            self.sealed_models,
            self.sealed_bytes
        )];
        if !self.apply {
            for model in &self.preferences.models {
                lines.push(format!(
                    "  {}  {}  {}",
                    model.repo,
                    model.revision.as_deref().unwrap_or("main"),
                    model.select.as_deref().unwrap_or("publisher Safetensors")
                ));
            }
            for p in &self.preferences.publishers {
                lines.push(format!(
                    "  {}/{}*  {}  up to {} per window",
                    p.author,
                    p.prefix,
                    p.tasks.join(", "),
                    p.limit
                ));
            }
            for repo in &self.preferences.exclude {
                lines.push(format!("  Exclude {repo}"));
            }
            lines.push(format!("Limits  {} attempts, {} bytes per model, {} bytes per pass. Vault limits also apply.", self.preferences.max_models,self.preferences.max_model_bytes,self.preferences.max_run_bytes));
            if let Some(seconds) = self.preferences.transfer_slice_seconds {
                lines.push(format!(
                    "Transfer slice  {seconds} seconds from the first request checkpoint"
                ));
            }
            if self.inbox.as_ref().is_some_and(|s| s.scan_only) {
                lines.push("No publisher contacted. --apply saves publisher metadata only.".into());
            } else {
                lines.push("No publisher contacted. --apply authorizes grants and downloads for eligible matches.".into());
            }
        }
        if let Some(info) = &self.inbox {
            lines.push(format!(
                "Publisher inbox  {}  {} queued, {} added, {} removed leads",
                if info.scan_only {
                    "scan only"
                } else {
                    "consume"
                },
                info.queued,
                info.added,
                info.removed
            ));
        }
        if self.transfer_slice_reached {
            lines.push("Transfer slice reached. Repeat the same pinned pass to continue.".into());
        }
        for e in &self.results {
            lines.push(format!(
                "  {}  {}  {}  {}  {}",
                e.repo,
                e.outcome,
                e.revision.as_deref().unwrap_or(""),
                e.plan_id.as_deref().unwrap_or(""),
                e.error.as_ref().map_or("", |err| err.code)
            ));
            if let Some(details) = &e.blocked_review {
                let reasons: Vec<_> = e
                    .blockers
                    .iter()
                    .copied()
                    .filter(|b| *b != Blocker::TransferBackendUnqualified)
                    .collect();
                if !reasons.is_empty() {
                    lines.push(format!(
                        "    Blockers  {}",
                        crate::present::blocker_names(&reasons)
                    ));
                }
                lines.push(format!(
                    "    License evidence  {}",
                    crate::present::evidence_name(details.license_status)
                ));
                if !details.missing_roles.is_empty() {
                    let roles = details
                        .missing_roles
                        .iter()
                        .copied()
                        .map(crate::present::role_word)
                        .collect::<Vec<_>>();
                    lines.push(format!("    Missing from selection  {}", roles.join(", ")));
                }
                if details.uncaptured_terms != 0 {
                    lines.push(format!(
                        "    Terms files not captured  {}",
                        details.uncaptured_terms
                    ));
                }
                if !details.policy_current {
                    lines.push("    Review policy has changed".into());
                }
            }
        }
        lines
            .iter()
            .map(|line| crate::present::sanitize_terminal(line))
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn full(&self) -> bool {
        self.attempted_models >= self.preferences.max_models
            || self.attempted_bytes >= self.preferences.max_run_bytes
    }
}

fn declined(c: &Catalog, repo: &str) -> Result<bool> {
    c.db.query_row("SELECT EXISTS(SELECT 1 FROM proposals WHERE decision='rejected' AND json_extract(document,'$.inventory.source.repo_id')=?1 COLLATE NOCASE)",[repo],|row|row.get(0)).map_err(db)
}
fn recorded(c: &Catalog, repo: &str, revision: &str) -> Result<bool> {
    c.db.query_row("SELECT EXISTS(SELECT 1 FROM custody WHERE repo_id=?1 COLLATE NOCASE AND resolved_revision=?2)",[repo,revision],|row|row.get(0)).map_err(db)
}

fn eligible(report: &Report, proposal: &review::Proposal) -> Option<&'static str> {
    let r = &proposal.review;
    if proposal.decision == Decision::Rejected {
        return Some("declined");
    }
    if !proposal.policy_current
        || r.inventory.license.status != EvidenceStatus::Matched
        || !r.terms_not_captured.is_empty()
        || r.blockers
            .iter()
            .any(|b| *b != Blocker::TransferBackendUnqualified)
    {
        return Some("blocked");
    }
    if r.selected_files
        .iter()
        .any(|f| f.size_bytes > crate::buffers::MAX_SINGLE_GET_BYTES)
    {
        return Some("file_limit");
    }
    if r.payload_bytes == 0 || r.payload_bytes > report.preferences.max_model_bytes {
        return Some("model_limit");
    }
    if r.payload_bytes
        > report
            .preferences
            .max_run_bytes
            .saturating_sub(report.attempted_bytes)
    {
        return Some("pass_limit");
    }
    None
}

// Start the clock after opening and reconciling existing staging. Even a slow
// restart can then commit a segment. Never delay publication of a complete set.
struct TransferSlice {
    limit: Option<Duration>,
    started: Option<Instant>,
}

impl TransferSlice {
    fn expired(&self, now: Instant) -> bool {
        self.started
            .zip(self.limit)
            .is_some_and(|(start, limit)| now.duration_since(start) >= limit)
    }

    fn proceed(&mut self, committed: u64, total: u64, now: Instant) -> bool {
        self.started.get_or_insert(now);
        committed == total || !self.expired(now)
    }
}

fn collect(
    cfg: &Config,
    model: &Model,
    report: &mut Report,
    entry: &mut Entry,
    slice: &mut TransferSlice,
    task: Option<&str>,
) -> Result<&'static str> {
    let repo = &model.repo;
    if report
        .preferences
        .exclude
        .iter()
        .any(|s| s.eq_ignore_ascii_case(repo))
    {
        return Ok("excluded");
    }
    let revision = model.revision.as_deref().unwrap_or("main");
    let original = {
        let c = open_catalog(cfg, false)?;
        if declined(&c, repo)? {
            return Ok("declined");
        }
        if recorded(&c, repo, revision)? {
            return Ok("revision_recorded");
        }
        review::destination(&c, cfg)?
    };
    report.network_contact = true;
    let resolved = match task {
        Some(task) => crate::hub::resolve_for_task(repo, revision, cfg.proxy(), task)?,
        None => crate::hub::resolve_routed(repo, revision, cfg.proxy())?,
    };
    let source = &resolved.inventory.source;
    if !source.repo_id.eq_ignore_ascii_case(repo)
        || (revision.len() == 40
            && revision.bytes().all(|b| b.is_ascii_hexdigit())
            && !source.resolved_revision.eq_ignore_ascii_case(revision))
    {
        return Ok("source_changed");
    }
    entry.revision = Some(source.resolved_revision.clone());
    let catalog = open_catalog(cfg, false)?;
    let current = review::destination(&catalog, cfg)?;
    if (original.0, original.1) != (current.0.clone(), current.1.clone()) {
        return Err(Error::new(
            "destination_changed",
            "Vault or volume changed while inspecting the publisher.",
        ));
    }
    if declined(&catalog, repo)? {
        return Ok("declined");
    }
    if recorded(&catalog, repo, &source.resolved_revision)? {
        return Ok("revision_recorded");
    }
    let proposal = review::save_choosing(&catalog, cfg, resolved, current, &model.choice())?;
    entry.plan_id = Some(proposal.plan_id.clone());
    let bytes = proposal.review.payload_bytes;
    entry.payload_bytes = Some(bytes);
    entry.blockers = proposal.review.blockers.clone();
    if let Some(reason) = eligible(report, &proposal) {
        if reason == "blocked" {
            entry.blocked_review = Some(BlockedReview::from_proposal(&proposal));
        }
        return Ok(reason);
    }
    let used = restore::volume_usage(&catalog, &cfg.storage.default_volume, None)?;
    if bytes > cfg.storage.max_stored_bytes.saturating_sub(used) {
        return Ok("storage_limit");
    }
    let week = watch::week_start(watch::unix_now()? as i64);
    let spent = watch::ledger_total(&catalog.db, &week)?;
    // Approved retries can already have paid for part or all of this plan.
    // Fetch always enforces the authoritative remaining-byte ledger.
    if proposal.decision == Decision::Pending
        && bytes
            > cfg
                .transfer
                .max_transfer_bytes_per_period
                .saturating_sub(spent)
    {
        return Ok("weekly_limit");
    }
    // Resolving the next pin can take longer than the rest of the slice.
    // Do not grant or reserve another payload after that delay.
    if slice.expired(Instant::now()) {
        return Ok("deferred_slice");
    }
    if proposal.decision == Decision::Pending {
        grant::record_in(
            &catalog,
            cfg,
            &proposal.plan_id,
            crate::transfer::measure_kernel_socket_buffers()?,
        )?;
    }
    drop(catalog);
    report.attempted_models += 1;
    report.attempted_bytes += bytes;
    let seal = match super::seal::fetch_protected_with_progress(
        cfg,
        &proposal.plan_id,
        &cfg.stage_dir(),
        |committed, total| {
            if slice.proceed(committed, total, Instant::now()) {
                return true;
            }
            entry.staged_bytes = Some(committed);
            false
        },
    ) {
        Err(e) if e.code == "transfer_paused" && entry.staged_bytes.is_some() => {
            return Ok("paused");
        }
        result => result?,
    };
    report.sealed_bytes += seal.size_bytes;
    report.sealed_models += 1;
    entry.protection_recorded = true;
    entry.protection_sidecar_synced = true;
    Ok("sealed")
}

fn prepare(
    cfg: &Config,
    mut preferences: Preferences,
    apply: bool,
    queued: bool,
) -> Result<Report> {
    preferences.validate(cfg, queued)?;
    preferences.max_run_bytes = preferences
        .max_run_bytes
        .min(cfg.storage.max_stored_bytes)
        .min(cfg.transfer.max_transfer_bytes_per_period);
    preferences.max_model_bytes = preferences.max_model_bytes.min(preferences.max_run_bytes);
    Ok(Report {
        schema_version: 1,
        ok: true,
        apply,
        network_contact: false,
        preferences,
        results: vec![],
        sealed_bytes: 0,
        sealed_models: 0,
        attempted_bytes: 0,
        attempted_models: 0,
        transfer_slice_reached: false,
        inbox: None,
        workspace_bytes: None,
    })
}

pub(crate) fn run(cfg: &Config, preferences: Preferences, apply: bool) -> Result<Report> {
    let mut report = prepare(cfg, preferences, apply, false)?;
    if !apply {
        return Ok(report);
    }
    let started = watch::unix_now()?;
    if !crate::download_window::allows(&cfg.schedule.download_window_utc, started)? {
        return Err(Error::new(
            "download_window_closed",
            "Retry keep within the configured download window.",
        ));
    }
    review::destination(&open_catalog(cfg, false)?, cfg)?;
    let (matches, _, limited) = scan(&mut report, |p, obs| {
        discovery::discover(cfg, &p.author, p.limit, obs)
    });
    if limited {
        return Ok(report);
    }
    let models = discovery::schedule(&report.preferences.models, matches, started);
    process(cfg, &mut report, models, None);
    Ok(report)
}

fn scan(
    report: &mut Report,
    mut list: impl FnMut(&Publisher, &mut discovery::Observations) -> Result<Vec<discovery::Lead>>,
) -> (Vec<discovery::Lead>, discovery::Observations, bool) {
    let mut matches = Vec::new();
    let mut observations = discovery::Observations::default();
    let mut stop = false;
    for p in &report.preferences.publishers {
        report.network_contact = true;
        match list(p, &mut observations) {
            Ok(leads) if !leads.is_empty() => {
                matches.extend(leads.into_iter().filter(|lead| p.matches(lead)));
            }
            result => {
                let mut entry = Entry::new(p.author.clone());
                entry.error = result.err();
                let limited = entry.error.as_ref().is_some_and(|e| {
                    e.code == "source_rate_limited" || e.retry_after_seconds.is_some()
                });
                entry.outcome = if entry.error.is_some() {
                    "discovery_failed"
                } else {
                    "empty_discovery"
                };
                report.results.push(entry);
                report.ok = false;
                if limited {
                    stop = true;
                    break;
                }
            }
        }
    }
    matches.retain(|lead| observations.consistent(lead));
    (matches, observations, stop)
}

pub(crate) use inbox::with_inbox;

fn process(cfg: &Config, report: &mut Report, models: Vec<Model>, tasks: Option<&inbox::Tasks>) {
    let mut slice = TransferSlice {
        limit: report
            .preferences
            .transfer_slice_seconds
            .map(Duration::from_secs),
        started: None,
    };
    let mut seen = BTreeSet::new();
    for model in models {
        if report.full() {
            break;
        }
        if !seen.insert((
            model.repo.to_ascii_lowercase(),
            model.revision.clone(),
            model.select.clone(),
        )) {
            continue;
        }
        let mut entry = Entry::new(model.repo.clone());
        entry.revision = model.revision.clone();
        let task = match tasks {
            Some(tasks) => match tasks.get(&(
                model.repo.clone(),
                model.revision.clone().unwrap_or_default(),
            )) {
                Some(task) => Some(task.as_str()),
                None => {
                    report.ok = false;
                    entry.outcome = "missing_task";
                    report.results.push(entry);
                    break;
                }
            },
            None => None,
        };
        match collect(cfg, &model, report, &mut entry, &mut slice, task) {
            Ok(outcome) => {
                entry.outcome = outcome;
                if !matches!(
                    outcome,
                    "sealed" | "revision_recorded" | "excluded" | "paused" | "deferred_slice"
                ) {
                    report.ok = false;
                }
            }
            Err(err) => {
                report.ok = false;
                entry.outcome = "failed";
                entry.error = Some(err);
            }
        }
        let stop = entry.error.as_ref().is_some_and(|err| {
            err.retry_after_seconds.is_some()
                || matches!(
                    err.code,
                    "writer_busy"
                        | "source_rate_limited"
                        | "download_window_closed"
                        | "destination_changed"
                        | "invalid_catalog"
                )
        });
        report.results.push(entry);
        report.transfer_slice_reached = slice.expired(Instant::now());
        if stop || report.transfer_slice_reached {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Inventory,
        hub::{CapturedEvidence, Resolution},
        plan::digest,
        vault::initialize,
    };

    #[test]
    fn slice_starts_at_the_first_checkpoint_and_allows_publication() {
        let now = Instant::now();
        let limit = Duration::from_secs(60);
        let mut slice = TransferSlice {
            limit: Some(limit),
            started: None,
        };
        assert!(!slice.expired(now));
        assert!(slice.proceed(128, 512, now));
        assert!(slice.proceed(256, 512, now + Duration::from_secs(59)));
        assert!(!slice.proceed(384, 512, now + limit));
        assert!(slice.proceed(512, 512, now + limit));
        assert!(slice.expired(now + limit));
        slice.limit = None;
        assert!(slice.proceed(384, 512, now + limit));
    }

    #[test]
    fn only_a_matching_publisher_prefix_and_task_can_select_a_pin() {
        let preference = Publisher {
            author: "org".into(),
            prefix: "chat-".into(),
            tasks: vec!["text-generation".into()],
            limit: 5,
        };
        for (id, task, expected) in [
            ("org/chat-new", Some("text-generation"), true),
            ("org/chat-new", None, false),
            ("org/chat-new", Some("image-to-text"), false),
            ("org2/chat-new", Some("text-generation"), false),
            ("org/repack-chat-new", Some("text-generation"), false),
        ] {
            assert_eq!(
                preference.matches(&discovery::Lead {
                    repo: id.into(),
                    revision: "a".repeat(40),
                    task: task.map(String::from)
                }),
                expected
            );
        }
    }

    #[test]
    fn pass_caps_blockers_and_repository_declines_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut cfg = Config::default_for(root.join("catalog"), root.join("models"));
        cfg.storage.min_free_bytes = 1_000_000;
        initialize(&cfg).unwrap();
        let mut inventory =
            Inventory::parse(include_str!("../../tests/fixtures/inventory.json")).unwrap();
        inventory.license.status = EvidenceStatus::Matched;
        let catalog = open_catalog(&cfg, false).unwrap();
        let mut proposal = review::save(
            &catalog,
            &cfg,
            Resolution {
                schema_version: 1,
                mode: "resolved_inventory",
                transfer_authorized: false,
                hub_repo_id: None,
                hub_created_at: None,
                inventory,
                terms_not_captured: vec![],
                evidence: vec![CapturedEvidence {
                    path: "LICENSE".into(),
                    sha256: digest(b"mit"),
                    text: "mit".into(),
                }],
            },
            review::destination(&catalog, &cfg).unwrap(),
        )
        .unwrap();
        drop(catalog);
        let prefs = Preferences::one("example/model".into(), None, None);
        let mut report = run(&cfg, prefs, false).unwrap();
        let bytes = proposal.review.payload_bytes;
        assert_eq!(eligible(&report, &proposal), None);
        report.preferences.max_run_bytes = bytes;
        report.attempted_bytes = 1;
        assert_eq!(eligible(&report, &proposal), Some("pass_limit"));
        report.attempted_bytes = 0;
        report.preferences.max_model_bytes = bytes - 1;
        assert_eq!(eligible(&report, &proposal), Some("model_limit"));
        report.preferences.max_model_bytes = bytes;
        proposal.review.inventory.license.status = EvidenceStatus::Unreviewed;
        assert_eq!(eligible(&report, &proposal), Some("blocked"));
        let saved = std::mem::take(&mut proposal.review.selected_files);
        proposal.review.blockers.push(Blocker::MissingRequiredRole);
        let mut entry = Entry::new("example/model".into());
        entry.outcome = "blocked";
        entry.blockers = proposal.review.blockers.clone();
        entry.blocked_review = Some(BlockedReview::from_proposal(&proposal));
        report.results.push(entry);
        let text = report.render();
        assert!(text.contains("Missing from selection  weight, config, tokenizer, license"));
        assert!(text.contains("License evidence  unreviewed"));
        assert!(text.contains("missing_required_role"));
        assert!(!text.contains("transfer_backend_unqualified"));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["results"][0]["blocked_review"]["missing_roles"],
            serde_json::json!(["weight", "config", "tokenizer", "license"])
        );
        proposal.review.selection.push("model.gguf".into());
        assert_eq!(
            BlockedReview::from_proposal(&proposal).missing_roles,
            [Role::Weight]
        );
        proposal.review.selection.clear();
        proposal.review.blockers.pop();
        proposal.review.selected_files = saved;
        proposal.review.inventory.license.status = EvidenceStatus::Matched;
        proposal
            .review
            .blockers
            .push(Blocker::LocalInventoryUntrusted);
        assert_eq!(eligible(&report, &proposal), Some("blocked"));
        review::decide(&cfg, &proposal.plan_id, Decision::Rejected).unwrap();
        let denied = run(
            &cfg,
            Preferences::one("EXAMPLE/model".into(), Some("b".repeat(40)), None),
            true,
        )
        .unwrap();
        assert_eq!(denied.results[0].outcome, "declined");
        assert!(!denied.network_contact);
        assert_eq!(denied.attempted_bytes, 0);
    }
}
