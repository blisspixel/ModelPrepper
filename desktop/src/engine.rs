//! Desktop requests reuse the same vault operations as the CLI.
use modelprepper::{
    Config, Error, cli,
    config::{FileChoice, SELECTED_GGUF_PROFILE},
    inventory::{EvidenceStatus, SourceFile},
    plan::{Blocker, digest},
    vault,
};
use std::{
    ops::Deref,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Approve,
    Reject,
    Fetch,
}

pub enum Job {
    Inspect {
        bundle: PathBuf,
        plan: String,
        reference: Option<String>,
    },
    Tools {
        path: PathBuf,
        name: String,
        confirm: Option<String>,
    },
    RestoreTools {
        plan: String,
        parent: PathBuf,
        confirm: Option<String>,
    },
    Settings,
    PreviewSchedule(PathBuf),
    CheckSchedule(PathBuf),
    SaveSettings(Box<crate::preferences::Change>),
    Events,
    PreviewSetup {
        root: String,
        backup_root: String,
        budget: String,
        reserve: String,
    },
    Create(Box<vault::Setup>),
    Open,
    PreviewVolume {
        vault_id: String,
        label: String,
        folder: PathBuf,
    },
    Register(Box<vault::VolumeRegistration>),
    PreviewRecovery,
    Recover(Box<vault::RecoveryPreview>),
    RestoreSnapshot {
        snapshot: PathBuf,
        sha256: Option<String>,
    },
    Backup {
        vault_id: String,
        output: PathBuf,
    },
    Preview {
        source: String,
        revision: String,
        select: String,
    },
    Review(Box<Intent>),
    List(Option<String>),
    Show(String),
    Act(Box<Reviewed>, Operation),
    CheckLocal(Box<Reviewed>, PathBuf),
    CopyLocal(Box<LocalCheck>),
    ReplicaOptions(String),
    Replica(Box<crate::replica::Request>),
    Verify {
        plan: String,
        volume: String,
    },
    SetProtect {
        plan: String,
        protect: bool,
    },
    RetentionPreview,
    ToolLinks {
        verify: bool,
    },
    LinkTools {
        model_plan_id: String,
        tool_plan_id: String,
        note: Option<String>,
    },
    DiscoverHub(modelprepper::hub_discovery::DiscoveryQuery),
    LoadDiscoverySnapshot {
        path: PathBuf,
    },
    NewsCheck {
        path: PathBuf,
    },
    VerifyLocator {
        manifest: PathBuf,
        plan: Option<String>,
    },
    VerifyLocatorIndex {
        index: PathBuf,
        plan: Option<String>,
    },
    RunnerHandoff {
        plan: String,
        target: modelprepper::runner::RunnerTarget,
    },
    VerifySignature {
        bundle: PathBuf,
        expected_public_key: Option<String>,
        policy: vault::SignaturePolicy,
        trust_anchor: Option<PathBuf>,
    },
    CheckDesktopUpdate {
        preview: bool,
    },
    SaveDesktopUpdate {
        preview: bool,
        tag: String,
        destination: PathBuf,
    },
}

pub enum Report {
    Inspection(vault::GgufInspection),
    Tools(vault::ToolReceipt),
    ToolRestore(vault::ToolRestore),
    Settings(Box<crate::preferences::Settings>),
    Events(vault::Status),
    Setup(vault::Setup),
    Volume(Box<vault::VolumeRegistration>),
    Recovery(Box<vault::RecoveryPreview>),
    Rebuilt(Box<vault::Rebuild>),
    CatalogRestored(Box<vault::CatalogRestore>),
    Library(Box<vault::Overview>),
    Backup(vault::CatalogBackup),
    Preview(Box<Intent>),
    Review(Box<Reviewed>),
    Sealed(vault::Seal),
    Local(Box<LocalCheck>),
    Adopted(vault::Adoption),
    ReplicaOptions(Box<crate::replica::Options>),
    Replica(vault::Replica),
    List(vault::ProposalPage),
    Verified(vault::SealedVerification),
    Retention(Box<vault::RetentionPreviewReport>),
    ToolLinks(Box<ToolLinksView>),
    Discovery(Box<modelprepper::hub_discovery::DiscoverySnapshot>),
    NewsInbox(Box<modelprepper::news::NewsInboxReport>),
    Locator(Box<modelprepper::locator::LocatorQualificationReport>),
    LocatorIndex(Box<modelprepper::locator::LocatorIndexReport>),
    Runner(Box<modelprepper::runner::RunnerHandoff>),
    SignatureVerified(Box<vault::BundleSignatureVerifyReport>),
    DesktopUpdate(Box<modelprepper::update::UpdateReport>),
}

pub struct ToolLinksView {
    pub report: vault::ToolLinksReport,
    /// `(plan_id, label)` pairs for preserved model plans.
    pub models: Vec<(String, String)>,
    /// `(plan_id, label)` pairs for saved local tool sets.
    pub tools: Vec<(String, String)>,
    /// True when produced by a successful `Job::LinkTools` write so the UI can clear the note draft.
    pub linked: bool,
}

/// Display a saved decision alongside the current route and storage settings.
/// The saved decision alone does not establish that a grant remains valid.
pub struct Reviewed {
    proposal: vault::Proposal,
    pub route: &'static str,
    pub profile: Option<String>,
    pub destination: PathBuf,
    pub destination_state: &'static str,
    pub read_only: bool,
    pub staging: PathBuf,
    pub weekly_limit: u64,
    pub storage_limit: u64,
    configuration: String,
    inherited_proxies: [Option<String>; 6],
    catalog: PathBuf,
}

impl Deref for Reviewed {
    type Target = vault::Proposal;

    fn deref(&self) -> &Self::Target {
        &self.proposal
    }
}

fn review_changed() -> Error {
    Error::new(
        "review_changed",
        "The review, decision or vault settings changed. Reopen the saved review and check the details.",
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Confirmation<'a> {
    plan_id: &'a str,
    decision: vault::Decision,
    created_at: i64,
    decided_at: Option<i64>,
    policy_current: bool,
    route: &'static str,
    destination: &'a Path,
    staging: &'a Path,
    weekly_limit: u64,
    storage_limit: u64,
}

impl Confirmation<'_> {
    fn check(self, shown: Self, operation: Operation, writable: bool) -> modelprepper::Result<()> {
        if self != shown {
            return Err(review_changed());
        }
        // Removing permission needs neither a live network nor a writable model disk.
        if operation == Operation::Reject {
            return Ok(());
        }
        if !self.policy_current {
            return Err(Error::new(
                "stale_policy",
                "Request a new review under the current vault policy.",
            ));
        }
        if self.route == "blocked" {
            return Err(Error::new(
                "invalid_proxy",
                "Check proxy settings before continuing.",
            ));
        }
        if !writable {
            return Err(Error::new(
                "volume_unavailable",
                "Connect the original destination disk and make sure it is writable.",
            ));
        }
        if operation == Operation::Fetch && self.decision != vault::Decision::Approved {
            return Err(Error::new(
                "approval_required",
                "Approve the saved review before downloading.",
            ));
        }
        Ok(())
    }
}

impl Reviewed {
    #[cfg(test)]
    pub(crate) fn for_test(
        config: &Config,
        text: &str,
        proposal: vault::Proposal,
    ) -> modelprepper::Result<Self> {
        Self::new(config, text, proposal)
    }

    fn new(config: &Config, text: &str, proposal: vault::Proposal) -> modelprepper::Result<Self> {
        let status = vault::status(config)?;
        let volume = status
            .volumes
            .into_iter()
            .find(|volume| {
                status.vault_id == proposal.review.vault_id
                    && volume.label == proposal.review.volume_label
                    && volume.volume_id == proposal.review.volume_id
            })
            .ok_or_else(review_changed)?;
        let profile = proposal.review.files_profile.clone().or_else(|| {
            proposal
                .policy_current
                .then(|| config.files.profile.clone())
        });
        Ok(Self {
            proposal,
            profile,
            route: status.network_route,
            destination: volume.path,
            destination_state: volume.state,
            read_only: volume.read_only,
            staging: config.stage_dir(),
            weekly_limit: config.transfer.max_transfer_bytes_per_period,
            storage_limit: config.storage.max_stored_bytes,
            configuration: digest(text.as_bytes()),
            inherited_proxies: inherited_proxies(config),
            catalog: config.catalog_path.clone(),
        })
    }

    fn confirmation(&self) -> Confirmation<'_> {
        Confirmation {
            plan_id: &self.plan_id,
            decision: self.decision,
            created_at: self.created_at,
            decided_at: self.decided_at,
            policy_current: self.policy_current,
            route: self.route,
            destination: &self.destination,
            staging: &self.staging,
            weekly_limit: self.weekly_limit,
            storage_limit: self.storage_limit,
        }
    }

    fn current(&self, config: &Config, text: &str) -> modelprepper::Result<Self> {
        if self.configuration != digest(text.as_bytes())
            || self.inherited_proxies != inherited_proxies(config)
            || self.catalog != config.catalog_path
        {
            return Err(review_changed());
        }
        // show_proposal binds the document digest to the plan and the catalog
        // to its vault and volume. Decision metadata is outside that digest.
        let proposal = vault::show_proposal(config, &self.plan_id)?;
        Self::new(config, text, proposal)
    }

    fn check(&self, config: &Config, text: &str, operation: Operation) -> modelprepper::Result<()> {
        let now = self.current(config, text)?;
        now.confirmation().check(
            self.confirmation(),
            operation,
            now.destination_state == "mounted" && !now.read_only,
        )
    }

    pub fn check_local_hold(&self) -> Option<&'static str> {
        (self.decision == vault::Decision::Rejected)
            .then_some("This review was rejected. Choose another review to check a folder.")
    }

    fn for_local(&self, config: &Config, text: &str) -> modelprepper::Result<Self> {
        let now = self.current(config, text)?;
        if now.confirmation() != self.confirmation() {
            return Err(review_changed());
        }
        if let Some(reason) = now.check_local_hold() {
            return Err(Error::new("proposal_rejected", reason));
        }
        Ok(now)
    }
}

/// The confirmation can be inspected, but the UI cannot edit its source or file set.
pub struct LocalCheck(LocalSummary);

pub struct LocalSummary {
    pub reviewed: Box<Reviewed>,
    pub source: PathBuf,
    pub verification: vault::Verification,
    pub size_bytes: u64,
}

impl Deref for LocalCheck {
    type Target = LocalSummary;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn matched_bytes(planned: &[SourceFile], selected: &[String]) -> modelprepper::Result<u64> {
    // The verifier sorts matched paths. A missing optional file costs nothing.
    let mut matched = 0;
    let mut size = 0_u64;
    for file in planned {
        if selected.binary_search(&file.path).is_ok() {
            matched += 1;
            size = size
                .checked_add(file.size_bytes)
                .ok_or_else(|| Error::new("size_overflow", "The matched file sizes overflowed."))?;
        }
    }
    if matched != selected.len() {
        return Err(Error::new(
            "verification_inconsistent",
            "The matched files differ from the saved selection.",
        ));
    }
    Ok(size)
}

fn blocks_copy(reason: &Blocker) -> bool {
    // Local copying uses no network budget. Check actual bytes and current disk
    // capacity rather than the estimate recorded before seeing the local folder.
    !matches!(
        reason,
        Blocker::TransferBackendUnqualified
            | Blocker::TransferBudgetExceeded
            | Blocker::InsufficientSpace
            | Blocker::RevisionTooLarge
    )
}

impl LocalCheck {
    fn report(
        reviewed: Box<Reviewed>,
        source: PathBuf,
        verification: vault::Verification,
    ) -> modelprepper::Result<Report> {
        let size_bytes = matched_bytes(&reviewed.review.selected_files, &verification.selected)?;
        Ok(Report::Local(Box::new(Self(LocalSummary {
            reviewed,
            source,
            verification,
            size_bytes,
        }))))
    }

    pub fn into_reviewed(self) -> Box<Reviewed> {
        self.0.reviewed
    }

    pub fn copy_hold(&self) -> Option<&'static str> {
        let review = &self.reviewed;
        if let Some(reason) = review.check_local_hold() {
            return Some(reason);
        }
        if !self.verification.ok || self.verification.selected.is_empty() {
            return Some("Check the missing or changed files before copying.");
        }
        if !review.policy_current {
            return Some("Request a new review under the current vault policy.");
        }
        let inventory = &review.review.inventory;
        if inventory.license.status != EvidenceStatus::Matched || inventory.license.paths.is_empty()
        {
            return Some("A matching license is required before copying.");
        }
        if !inventory.complete || review.review.blockers.iter().any(blocks_copy) {
            return Some("Resolve the file or license issues in this review before copying.");
        }
        if self.size_bytes > review.storage_limit {
            return Some("The matched files exceed the vault storage limit.");
        }
        if review.destination_state != "mounted" || review.read_only {
            return Some("Connect the original destination disk and make sure it is writable.");
        }
        None
    }
}

/// Only this module can construct the request used by the online review.
/// The UI gets the original, immutable, offline preview.
pub struct Intent {
    preview: vault::AddPreview,
    configuration: String,
    inherited_proxies: [Option<String>; 6],
    vault_id: String,
    volume_id: String,
}

impl Deref for Intent {
    type Target = vault::AddPreview;

    fn deref(&self) -> &Self::Target {
        &self.preview
    }
}

// The core chooses the route. Guard changes to its environment inputs too, as
// the public route label alone cannot distinguish two proxies of the same type.
// Keep only digests in memory. No proxy addresses go into the view or errors.
fn inherited_proxies(config: &Config) -> [Option<String>; 6] {
    if config.proxy().is_some() {
        return Default::default();
    }
    [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]
    .map(|name| std::env::var_os(name).map(|value| digest(value.as_encoded_bytes())))
}

fn changed() -> Error {
    Error::new(
        "preview_changed",
        "The configuration, route or destination changed. Preview again before contacting Hugging Face.",
    )
}

fn choice(select: Vec<String>) -> FileChoice {
    FileChoice {
        profile: (!select.is_empty()).then(|| SELECTED_GGUF_PROFILE.to_owned()),
        select,
    }
}

fn preview(
    config: &Config,
    configuration: String,
    source: &str,
    revision: &str,
    choice: &FileChoice,
) -> modelprepper::Result<Intent> {
    let preview = vault::preview_add(config, source, revision, choice)?;
    let status = vault::status(config)?;
    let volume = status
        .volumes
        .into_iter()
        .find(|v| {
            v.label == config.storage.default_volume
                && v.path == preview.destination
                && v.state == "mounted"
        })
        .ok_or_else(changed)?;
    Ok(Intent {
        preview,
        configuration,
        inherited_proxies: inherited_proxies(config),
        vault_id: status.vault_id,
        volume_id: volume.volume_id,
    })
}

fn checked_choice(
    config: &Config,
    configuration: String,
    intent: &Intent,
) -> modelprepper::Result<FileChoice> {
    if configuration != intent.configuration
        || inherited_proxies(config) != intent.inherited_proxies
    {
        return Err(changed());
    }
    let choice = choice(intent.select.clone());
    let now = preview(
        config,
        configuration,
        &intent.repo_id,
        &intent.requested_revision,
        &choice,
    )?;
    // Free space may fluctuate. The core measures it again when saving the review.
    if now.vault_id != intent.vault_id
        || now.volume_id != intent.volume_id
        || now.destination != intent.destination
        || now.staging != intent.staging
        || now.profile != intent.profile
        || now.network_route != intent.network_route
        || now.reserve_bytes != intent.reserve_bytes
        || now.storage_limit_bytes != intent.storage_limit_bytes
    {
        return Err(changed());
    }
    if now.network_route == "blocked" {
        return Err(Error::new(
            "invalid_proxy",
            "Check proxy settings before review.",
        ));
    }
    Ok(choice)
}

fn optional(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn create(path: &Path, plan: &vault::Setup) -> modelprepper::Result<vault::Setup> {
    plan.create_confirmed(path)
}

pub fn run(
    config_path: &Path,
    job: Job,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<Report, String> {
    execute(config_path, job, progress).map_err(|error| error.to_string())
}

fn execute(
    path: &Path,
    job: Job,
    mut progress: impl FnMut(u64, u64) -> bool,
) -> modelprepper::Result<Report> {
    let load = || {
        let text = cli::read_text(path)?;
        let config = vault::locate(&Config::parse(&text)?, path)?;
        Ok::<_, Error>((config, text))
    };
    match job {
        Job::PreviewSetup {
            root,
            backup_root,
            budget,
            reserve,
        } => {
            let backup = (!backup_root.is_empty()).then(|| Path::new(&backup_root));
            if backup.is_some_and(|folder| !folder.is_absolute()) {
                return Err(Error::new(
                    "invalid_backup_root",
                    "Enter the full path to a backup folder or leave it empty.",
                ));
            }
            vault::setup_with_backup(
                path,
                (!root.is_empty()).then(|| Path::new(&root)),
                backup,
                optional(&budget),
                optional(&reserve),
                false,
            )
            .map(Report::Setup)
        }
        Job::Create(plan) => create(path, &plan).map(Report::Setup),
        Job::Backup { vault_id, output } => {
            if !output.is_absolute() || output.file_name().is_none() {
                return Err(Error::new(
                    "invalid_output",
                    "Enter the full path to a new backup file.",
                ));
            }
            vault::backup_catalog_for(&load()?.0, &output, Some(&vault_id)).map(Report::Backup)
        }
        Job::PreviewVolume {
            vault_id,
            label,
            folder,
        } => {
            let plan = vault::register_volume(path, &label, &folder, None)?;
            if plan.vault_id != vault_id {
                return Err(Error::new(
                    "vault_changed",
                    "Open the correct library before adding a disk.",
                ));
            }
            Ok(Report::Volume(Box::new(plan)))
        }
        Job::Register(plan) => {
            vault::register_volume(path, &plan.label, &plan.path, Some(&plan.confirmation))
                .map(Box::new)
                .map(Report::Volume)
        }
        Job::PreviewRecovery => vault::preview_recovery(&load()?.0)
            .map(Box::new)
            .map(Report::Recovery),
        Job::Recover(preview) => {
            vault::recover_missing_with_progress(&load()?.0, &preview, |done, total| {
                progress(done, total);
            })
            .map(Box::new)
            .map(Report::Rebuilt)
        }
        Job::RestoreSnapshot { snapshot, sha256 } => vault::restore_catalog_snapshot_with_progress(
            &load()?.0,
            &snapshot,
            sha256.as_deref(),
            |done, total| {
                progress(done, total);
            },
        )
        .map(Box::new)
        .map(Report::CatalogRestored),
        Job::Settings => crate::preferences::load(path).map(Report::Settings),
        Job::PreviewSchedule(binary) => {
            crate::preferences::preview(path, &binary).map(Report::Settings)
        }
        Job::CheckSchedule(binary) => {
            crate::preferences::check_schedule(path, &binary).map(Report::Settings)
        }
        Job::SaveSettings(change) => crate::preferences::save(path, *change).map(Report::Settings),
        Job::Events => vault::status(&load()?.0).map(Report::Events),
        Job::Open => vault::overview(&load()?.0)
            .map(Box::new)
            .map(Report::Library),
        Job::Preview {
            source,
            revision,
            select,
        } => {
            let (config, text) = load()?;
            let files = choice(optional(&select).map(str::to_owned).into_iter().collect());
            let intent = preview(
                &config,
                digest(text.as_bytes()),
                source.trim(),
                optional(&revision).unwrap_or("main"),
                &files,
            )?;
            Ok(Report::Preview(Box::new(intent)))
        }
        Job::Review(intent) => {
            let (config, text) = load()?;
            let files = checked_choice(&config, digest(text.as_bytes()), &intent)?;
            let proposal =
                vault::propose(&config, &intent.repo_id, &intent.requested_revision, &files)?;
            Ok(Report::Review(Box::new(Reviewed::new(
                &config, &text, proposal,
            )?)))
        }
        Job::List(after) => vault::proposals(&load()?.0, after.as_deref(), 50).map(Report::List),
        Job::Show(plan) => {
            let (config, text) = load()?;
            let proposal = vault::show_proposal(&config, &plan)?;
            Ok(Report::Review(Box::new(Reviewed::new(
                &config, &text, proposal,
            )?)))
        }
        Job::Act(mut reviewed, operation) => {
            let (config, text) = load()?;
            reviewed.check(&config, &text, operation)?;
            let decision = match operation {
                Operation::Approve => vault::Decision::Approved,
                Operation::Reject => vault::Decision::Rejected,
                Operation::Fetch => {
                    return vault::fetch_with_progress(
                        &config,
                        &reviewed.plan_id,
                        &reviewed.staging,
                        progress,
                    )
                    .map(Report::Sealed);
                }
            };
            reviewed.proposal = vault::decide(&config, &reviewed.plan_id, decision)?;
            Ok(Report::Review(reviewed))
        }
        Job::ReplicaOptions(plan) => {
            crate::replica::options(&load()?.0, &plan, progress).map(Report::ReplicaOptions)
        }
        Job::Replica(request) => {
            crate::replica::execute(&load()?.0, *request, progress).map(Report::Replica)
        }
        Job::CheckLocal(mut reviewed, source) => {
            if !source.is_absolute() {
                return Err(Error::new(
                    "invalid_source",
                    "Enter the full path to a local model folder.",
                ));
            }
            let (config, text) = load()?;
            *reviewed = reviewed.for_local(&config, &text)?;
            let verification = vault::verify_local_with_progress(
                &config,
                &reviewed.plan_id,
                &source,
                |done, total| {
                    progress(done, total);
                },
            )?;
            LocalCheck::report(reviewed, source, verification)
        }
        Job::CopyLocal(mut check) => {
            let (config, text) = load()?;
            *check.0.reviewed = check.reviewed.for_local(&config, &text)?;
            if let Some(reason) = check.copy_hold() {
                return Err(Error::new("copy_blocked", reason));
            }
            match vault::copy_local_with_progress(
                &config,
                &check.reviewed.plan_id,
                &check.source,
                &check.verification.selected,
                |phase, done, total| {
                    if phase != "recording" {
                        progress(done, total);
                    }
                },
            )? {
                vault::Outcome::Recorded(receipt) => Ok(Report::Adopted(receipt)),
                vault::Outcome::Mismatch(report) => {
                    LocalCheck::report(check.0.reviewed, check.0.source, report)
                }
            }
        }
        Job::Inspect {
            bundle,
            plan,
            reference,
        } => {
            let report = vault::inspect_gguf(&bundle, reference.as_deref())?;
            if report.bundle_id != plan {
                return Err(Error::new(
                    "bundle_changed",
                    "This folder now identifies another selection. Verify the copy again.",
                ));
            }
            Ok(Report::Inspection(report))
        }
        Job::Tools {
            path,
            name,
            confirm,
        } => {
            if !path.is_absolute() {
                return Err(Error::new(
                    "invalid_tool_folder",
                    "Choose a local folder using its full path.",
                ));
            }
            vault::keep_tools_with_progress(
                &load()?.0,
                &path,
                &name,
                confirm.as_deref(),
                |done, total| {
                    progress(done, total);
                },
            )
            .map(Report::Tools)
        }
        Job::RestoreTools {
            plan,
            parent,
            confirm,
        } => {
            if !parent.is_absolute() {
                return Err(Error::new(
                    "invalid_tool_folder",
                    "Choose an existing parent folder using its full path.",
                ));
            }
            vault::restore_tools_with_progress(
                &load()?.0,
                &plan,
                &parent,
                confirm.as_deref(),
                |done, total| {
                    progress(done, total);
                },
            )
            .map(Report::ToolRestore)
        }
        Job::Verify { plan, volume } => {
            vault::verify_sealed_with_progress(&load()?.0, &plan, Some(&volume), progress)
                .map(Report::Verified)
        }
        Job::SetProtect { plan, protect } => {
            let located = load()?.0;
            if protect {
                vault::protect_plan(&located, &plan, None)?;
            } else {
                vault::unprotect_plan(&located, &plan)?;
            }
            vault::overview(&located).map(Box::new).map(Report::Library)
        }
        Job::RetentionPreview => {
            let located = load()?.0;
            let policy = vault::RetentionPolicy::default_for(&located);
            vault::retention_preview(&located, policy)
                .map(Box::new)
                .map(Report::Retention)
        }
        Job::ToolLinks { verify } => {
            let located = load()?.0;
            build_tool_links_view(&located, verify, false)
        }
        Job::LinkTools {
            model_plan_id,
            tool_plan_id,
            note,
        } => {
            let located = load()?.0;
            vault::link_tools(&located, &model_plan_id, &tool_plan_id, note.as_deref())?;
            build_tool_links_view(&located, false, true)
        }
        Job::DiscoverHub(query) => {
            let located = load()?.0;
            modelprepper::hub_discovery::discover_hub(&query, located.proxy())
                .map(Box::new)
                .map(Report::Discovery)
        }
        Job::LoadDiscoverySnapshot { path } => modelprepper::hub_discovery::load_snapshot(&path)
            .map(Box::new)
            .map(Report::Discovery),
        Job::NewsCheck { path } => modelprepper::news::read_feed_files(&[path], 30)
            .map(Box::new)
            .map(Report::NewsInbox),
        Job::VerifyLocator { manifest, plan } => {
            modelprepper::locator::qualify_file(&manifest, path, plan.as_deref())
                .map(Box::new)
                .map(Report::Locator)
        }
        Job::VerifyLocatorIndex { index, plan } => {
            modelprepper::locator::qualify_index_file(&index, path, plan.as_deref())
                .map(Box::new)
                .map(Report::LocatorIndex)
        }
        Job::RunnerHandoff { plan, target } => {
            modelprepper::runner::handoff(&load()?.0, &plan, target)
                .map(Box::new)
                .map(Report::Runner)
        }
        Job::VerifySignature {
            bundle,
            expected_public_key,
            policy,
            trust_anchor,
        } => vault::verify_bundle_signature_with_options(
            &bundle,
            expected_public_key.as_deref(),
            policy,
            trust_anchor.as_deref(),
        )
        .map(Box::new)
        .map(Report::SignatureVerified),
        Job::CheckDesktopUpdate { preview } => desktop_update(path, preview, None, None),
        Job::SaveDesktopUpdate {
            preview,
            tag,
            destination,
        } => {
            if !destination.is_absolute() {
                return Err(Error::new(
                    "invalid_output",
                    "Choose a folder with its full path.",
                ));
            }
            desktop_update(path, preview, Some(tag), Some(destination))
        }
    }
}

fn desktop_update(
    path: &Path,
    preview: bool,
    tag: Option<String>,
    destination: Option<PathBuf>,
) -> modelprepper::Result<Report> {
    let text = cli::read_text(path)?;
    let proxy = Config::parse(&text)?.proxy().map(str::to_owned);
    modelprepper::update::run_routed(
        &modelprepper::update::UpdateOptions {
            check: destination.is_none(),
            yes: destination.is_some(),
            version: tag,
            product: modelprepper::update::UpdateProduct::Desktop,
            preview,
            destination,
        },
        proxy.as_deref(),
    )
    .map(Box::new)
    .map(Report::DesktopUpdate)
}

fn build_tool_links_view(
    located: &Config,
    verify: bool,
    linked: bool,
) -> Result<Report, modelprepper::Error> {
    let report = vault::tool_links(located, None, verify)?;
    let overview = vault::overview(located)?;
    let mut models = Vec::new();
    let mut tools = Vec::new();
    for copy in &overview.preserved {
        let short: String = copy.plan_id.chars().take(12).collect();
        let label = format!("{} ({short})", copy.repo_id);
        if crate::restore::is_tool(&copy.repo_id, &copy.provenance) {
            tools.push((copy.plan_id.clone(), label));
        } else {
            models.push((copy.plan_id.clone(), label));
        }
    }
    Ok(Report::ToolLinks(Box::new(ToolLinksView {
        report,
        models,
        tools,
        linked,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(path: &Path, job: Job) -> Result<Report, String> {
        super::run(path, job, |_, _| {
            panic!("offline operation reached transfer progress")
        })
    }

    fn approved() -> Confirmation<'static> {
        Confirmation {
            plan_id: "shown",
            decision: vault::Decision::Approved,
            created_at: 100,
            decided_at: Some(200),
            policy_current: true,
            route: "direct",
            destination: Path::new("models"),
            staging: Path::new("downloads"),
            weekly_limit: 500,
            storage_limit: 1000,
        }
    }

    #[test]
    fn every_action_requires_the_displayed_review_and_decision() {
        let shown = approved();
        for now in [
            Confirmation {
                plan_id: "different",
                ..shown
            },
            Confirmation {
                decision: vault::Decision::Rejected,
                ..shown
            },
            Confirmation {
                decided_at: Some(201),
                ..shown
            },
            Confirmation {
                policy_current: false,
                ..shown
            },
            Confirmation {
                route: "socks5h",
                ..shown
            },
            Confirmation {
                destination: Path::new("other"),
                ..shown
            },
            Confirmation {
                staging: Path::new("other"),
                ..shown
            },
            Confirmation {
                weekly_limit: 501,
                ..shown
            },
            Confirmation {
                storage_limit: 1001,
                ..shown
            },
        ] {
            for op in [Operation::Approve, Operation::Reject, Operation::Fetch] {
                assert_eq!(
                    now.check(shown, op, true).unwrap_err().code,
                    "review_changed"
                );
            }
        }
    }

    #[test]
    fn rejection_stays_available_offline_even_when_policy_is_stale() {
        let shown = approved();
        let stale = Confirmation {
            policy_current: false,
            ..shown
        };
        let blocked = Confirmation {
            route: "blocked",
            ..shown
        };
        let both = Confirmation {
            route: "blocked",
            ..stale
        };
        for now in [stale, blocked, both] {
            now.check(now, Operation::Reject, false).unwrap();
            for op in [Operation::Approve, Operation::Fetch] {
                assert!(now.check(now, op, true).is_err());
            }
        }
        let pending = Confirmation {
            decision: vault::Decision::Pending,
            decided_at: None,
            ..shown
        };
        assert_eq!(
            pending
                .check(pending, Operation::Fetch, true)
                .unwrap_err()
                .code,
            "approval_required"
        );
        pending.check(pending, Operation::Approve, true).unwrap();
        for op in [Operation::Approve, Operation::Fetch] {
            assert_eq!(
                shown.check(shown, op, false).unwrap_err().code,
                "volume_unavailable"
            );
            shown.check(shown, op, true).unwrap();
        }
    }

    fn setup(folder: &Path) -> (PathBuf, vault::Setup) {
        let folder = folder.canonicalize().unwrap();
        let path = folder.join("config.toml");
        let root = folder.join("vault");
        let job = Job::PreviewSetup {
            root: root.to_str().unwrap().into(),
            backup_root: String::new(),
            budget: String::new(),
            reserve: "1MB".into(),
        };
        let Report::Setup(plan) = run(&path, job).unwrap() else {
            panic!()
        };
        assert!(!root.exists() && !path.exists());
        assert_eq!(plan.budget_bytes, plan.suggested_budget_bytes);
        assert!(plan.vault_id.is_none());
        assert!(plan.backup_root.is_none());
        (path, plan)
    }

    #[test]
    fn local_totals_count_only_matched_files_and_refuse_unknown_paths() {
        let mut files =
            modelprepper::Inventory::parse(include_str!("../../tests/fixtures/inventory.json"))
                .unwrap()
                .files;
        let matched = ["LICENSE".into(), "model.safetensors".into()];
        assert_eq!(matched_bytes(&files, &matched).unwrap(), 5120);
        assert_eq!(matched_bytes(&files, &[]).unwrap(), 0);
        for invalid in [
            vec!["unknown".into()],
            vec!["LICENSE".into(), "LICENSE".into()],
        ] {
            assert_eq!(
                matched_bytes(&files, &invalid).unwrap_err().code,
                "verification_inconsistent"
            );
        }
        files
            .iter_mut()
            .find(|file| file.path == "LICENSE")
            .unwrap()
            .size_bytes = u64::MAX;
        assert_eq!(
            matched_bytes(&files, &matched).unwrap_err().code,
            "size_overflow"
        );
    }

    #[test]
    fn local_copy_retains_source_and_license_checks_without_transfer_limits() {
        assert!(!blocks_copy(&Blocker::TransferBudgetExceeded));
        assert!(!blocks_copy(&Blocker::TransferBackendUnqualified));
        assert!(blocks_copy(&Blocker::LicenseNotAllowed));
        assert!(blocks_copy(&Blocker::MissingUpstreamHash));
        assert!(blocks_copy(&Blocker::IncompleteGgufSet));
    }

    #[test]
    fn optional_backup_folder_must_be_an_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("config.toml");
        for backup_root in ["relative", "   "] {
            let job = Job::PreviewSetup {
                root: root.join("vault").to_str().unwrap().into(),
                backup_root: backup_root.into(),
                budget: "1MB".into(),
                reserve: "1MB".into(),
            };
            assert!(
                run(&path, job)
                    .err()
                    .unwrap()
                    .starts_with("invalid_backup_root")
            );
        }
        assert!(!path.exists());
    }

    #[test]
    fn create_keeps_the_previewed_backup_folder_without_copying_any_models() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("config.toml");
        let backup = root.join("backup folder");
        fs::create_dir(&backup).unwrap();
        let job = Job::PreviewSetup {
            root: root.join("vault").to_str().unwrap().into(),
            backup_root: backup.to_str().unwrap().into(),
            budget: "1MB".into(),
            reserve: "1MB".into(),
        };
        let Report::Setup(plan) = run(&path, job).unwrap() else {
            panic!()
        };
        assert_eq!(plan.backup_root.as_ref(), Some(&backup));
        assert!(plan.shared_filesystem);
        #[cfg(unix)]
        {
            fs::rename(&backup, root.join("detached")).unwrap();
            fs::create_dir(&backup).unwrap();
            assert!(
                create(&path, &plan)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("setup_changed")
            );
            assert!(!path.exists());
            fs::remove_dir(&backup).unwrap();
            fs::rename(root.join("detached"), &backup).unwrap();
        }
        assert!(fs::read_dir(&backup).unwrap().next().is_none());
        run(&path, Job::Create(Box::new(plan))).unwrap();
        let Report::Library(library) = run(&path, Job::Open).unwrap() else {
            panic!()
        };
        assert!(
            library
                .volumes
                .iter()
                .any(|v| v.path == backup && v.state == "mounted")
        );
        assert!(library.replicas.is_empty());
    }

    fn preview_model(path: &Path, select: &str) -> Box<Intent> {
        let job = Job::Preview {
            source: "https://huggingface.co/example/model/".into(),
            revision: String::new(),
            select: select.into(),
        };
        let Report::Preview(intent) = run(path, job).unwrap() else {
            panic!()
        };
        assert_eq!(intent.repo_id, "example/model");
        assert_eq!(intent.requested_revision, "main");
        assert!(!intent.network_contact && !intent.transfer_authorized);
        assert!(intent.payload_bytes.is_none() && intent.workspace_bytes.is_none());
        intent
    }

    #[test]
    fn snapshot_checks_the_displayed_vault_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        let Report::Setup(created) = run(&path, Job::Create(Box::new(plan))).unwrap() else {
            panic!()
        };
        let id = created.vault_id.unwrap();
        let output = path.with_file_name("private snapshot.sqlite3");
        let save = |vault_id: &str, dest: &Path| {
            run(
                &path,
                Job::Backup {
                    vault_id: vault_id.into(),
                    output: dest.into(),
                },
            )
        };
        assert!(save(&id, Path::new("relative.db")).is_err());
        assert!(
            save("different", &output)
                .err()
                .unwrap()
                .contains("vault_changed")
        );
        assert!(!output.exists());
        let Report::Backup(receipt) = save(&id, &output).unwrap() else {
            panic!()
        };
        assert_eq!(receipt.vault_id, id);
        assert_eq!(receipt.sha256.len(), 64);
        let original = std::fs::read(&output).unwrap();
        assert_eq!(receipt.size_bytes, original.len() as u64);
        assert!(original.starts_with(b"SQLite format 3"));
        assert!(save(&id, &output).is_err());
        assert_eq!(std::fs::read(output).unwrap(), original);
    }

    #[test]
    fn setup_then_preview_preserves_limits_and_creates_no_reviews() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        let budget = plan.budget_bytes;
        let Report::Setup(created) = run(&path, Job::Create(Box::new(plan))).unwrap() else {
            panic!()
        };
        assert!(!created.transfer_authorized);
        let Report::Library(library) = run(&path, Job::Open).unwrap() else {
            panic!()
        };
        assert_eq!(library.state, "ready");
        assert_eq!(created.vault_id.as_ref(), Some(&library.vault_id));
        assert!(library.preserved.is_empty() && library.replicas.is_empty());
        let model = preview_model(&path, "folder/model.gguf");
        assert_eq!(model.storage_limit_bytes, budget);
        assert_eq!(model.reserve_bytes, 1_000_000);
        assert_eq!(model.destination, created.models);
        assert_eq!(model.profile, SELECTED_GGUF_PROFILE);
        assert_eq!(model.select, ["folder/model.gguf"]);
        let Report::List(page) = run(&path, Job::List(None)).unwrap() else {
            panic!()
        };
        assert!(page.proposals.is_empty());
        assert!(run(&path, Job::Show("0".repeat(64))).is_err());
        assert!(
            run(
                &path,
                Job::Verify {
                    plan: "0".repeat(64),
                    volume: library.volumes[0].label.clone()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn create_refuses_a_different_config_path_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        let other = path.with_file_name("other.toml");
        let root = plan.models.parent().unwrap().to_owned();
        assert!(run(&other, Job::Create(Box::new(plan))).is_err());
        assert!(!root.exists() && !path.exists() && !other.exists());
    }

    #[test]
    fn review_rechecks_the_proxy_endpoint_and_quota_before_contact() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        run(&path, Job::Create(Box::new(plan))).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        let routed = format!("{original}\n[network]\nproxy = 'socks5h://127.0.0.1:1'\n");
        fs::write(&path, &routed).unwrap();
        let first = preview_model(&path, "");
        assert_eq!(first.network_route, "socks5h");
        let loaded = vault::locate(&Config::parse(&routed).unwrap(), &path).unwrap();
        assert_eq!(
            checked_choice(&loaded, digest(routed.as_bytes()), &first).unwrap(),
            FileChoice::default()
        );
        fs::write(&path, routed.replace(":1'", ":2'")).unwrap();
        let error = run(&path, Job::Review(first)).err().unwrap();
        assert!(error.starts_with("preview_changed"), "{error}");
        assert!(!error.contains("127.0.0.1"));
        let second = preview_model(&path, "small.gguf");
        modelprepper::settings::set(&path, "quota", "1234567").unwrap();
        assert!(
            run(&path, Job::Review(second))
                .err()
                .unwrap()
                .starts_with("preview_changed")
        );
    }
}
