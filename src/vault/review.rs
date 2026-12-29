//! Durable source reviews. Only the internal online resolver can create one.
use super::{Catalog, db, identities, open_catalog, report};
use crate::{
    Config, Error, Inventory, Result, build_plan_selecting,
    config::FileChoice,
    hub::{CapturedEvidence, Resolution, UncapturedTerms},
    inventory::SourceFile,
    plan::{Blocker, digest},
    validation::validate_hex,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

const DOMAIN: &str = "modelprepper.source-review.v1";
const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Pending,
    Approved,
    Rejected,
}

impl Decision {
    fn parse(text: &str) -> Result<Self> {
        match text {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            _ => Err(invalid()),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReview {
    pub schema_version: u32,
    pub domain: String,
    pub vault_id: String,
    pub volume_id: String,
    pub volume_label: String,
    pub policy_digest: String,
    pub inventory: Inventory,
    pub evidence: Vec<CapturedEvidence>,
    /// Terms files kept in the selection whose text was not captured. Omitted
    /// when empty, so reviews without them keep their identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms_not_captured: Vec<UncapturedTerms>,
    pub selected_files: Vec<SourceFile>,
    pub excluded_files: Vec<String>,
    pub payload_bytes: u64,
    pub min_free_bytes: u64,
    pub workspace_bytes: Option<u64>,
    pub blockers: Vec<Blocker>,
    /// The file profile this review used. Always present when a selection is
    /// named; otherwise present only when it differs from the vault's `[files]
    /// profile`. Absent keeps default review documents unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_profile: Option<String>,
    /// The GGUF paths named for this review, sorted. Absent when none were named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selection: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Proposal {
    pub schema_version: u32,
    pub plan_id: String,
    pub decision: Decision,
    pub created_at: i64,
    pub observed_available_bytes: u64,
    pub decided_at: Option<i64>,
    pub policy_current: bool,
    pub transfer_authorized: bool,
    pub review: SourceReview,
}

#[derive(Debug, Serialize)]
pub struct ProposalSummary {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub payload_bytes: u64,
    pub decision: Decision,
    pub policy_current: bool,
    pub blocker_count: usize,
}

#[derive(Debug, Serialize)]
pub struct ProposalPage {
    pub schema_version: u32,
    pub proposals: Vec<ProposalSummary>,
    pub next_after: Option<String>,
}

fn invalid() -> Error {
    Error::new(
        "invalid_proposal",
        "stored source review is invalid; retain the catalog and inspect it before retrying",
    )
}

pub(super) fn destination(catalog: &Catalog, config: &Config) -> Result<(String, String, u64)> {
    let status = report(catalog, config)?;
    if status.state != "ready" {
        return Err(Error::new(
            "vault_not_ready",
            "finish vault initialization before proposing a source",
        ));
    }
    let volume = status
        .volumes
        .iter()
        .find(|v| v.label == config.storage.default_volume)
        .expect("validated config and catalog");
    let available = volume
        .available_bytes
        .filter(|_| volume.state == "mounted")
        .ok_or_else(|| {
            Error::new(
                "volume_unavailable",
                "connect the configured destination disk with its original identity",
            )
        })?;
    Ok((status.vault_id, volume.volume_id.clone(), available))
}

/// Offline intent only. Neither the requested revision nor selected paths are verified.
#[derive(Serialize)]
pub struct AddPreview {
    pub schema_version: u32,
    pub status: &'static str,
    pub repo_id: String,
    pub requested_revision: String,
    pub profile: String,
    pub select: Vec<String>,
    pub publisher_host: &'static str,
    pub network_route: &'static str,
    pub hardware_memory_bytes: Option<u64>,
    pub destination: std::path::PathBuf,
    pub staging: std::path::PathBuf,
    pub available_bytes: u64,
    pub reserve_bytes: u64,
    pub storage_limit_bytes: u64,
    pub payload_bytes: Option<u64>,
    pub workspace_bytes: Option<u64>,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

pub fn preview_add(
    config: &Config,
    repo: &str,
    revision: &str,
    choice: &FileChoice,
) -> Result<AddPreview> {
    let repo_id = crate::validation::normalize_repo(repo)?;
    crate::validation::validate_revision(revision)?;
    config.check_file_choice(choice)?;
    let catalog = open_catalog(config, false)?;
    let (_, _, available_bytes) = destination(&catalog, config)?;
    let volume = config
        .volumes
        .iter()
        .find(|v| v.label == config.storage.default_volume)
        .expect("validated destination");
    let (profile, select) = choice.normalized(config);
    Ok(AddPreview {
        schema_version: 1,
        status: "add_preview",
        repo_id,
        requested_revision: revision.into(),
        profile: profile.unwrap_or_else(|| config.files.profile.clone()),
        select,
        publisher_host: crate::fit::PUBLISHER_HOST,
        network_route: crate::network::label(config.proxy()),
        hardware_memory_bytes: crate::fit::probe_hardware().total_memory_bytes,
        destination: volume.path.clone(),
        staging: config.stage_dir(),
        available_bytes,
        reserve_bytes: config.storage.min_free_bytes,
        storage_limit_bytes: config.storage.max_stored_bytes,
        payload_bytes: None,
        workspace_bytes: None,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Resolves inside the trust boundary; accepts no imported resolution or plan JSON.
/// `choice` applies a file profile and GGUF selection on top of the vault policy;
/// the default choice keeps the vault's profile. It is checked before any request.
pub fn propose(
    config: &Config,
    repo: &str,
    revision: &str,
    choice: &FileChoice,
) -> Result<Proposal> {
    config.check_file_choice(choice)?;
    let original = {
        let catalog = open_catalog(config, false)?;
        destination(&catalog, config)?
    }; // Never hold the writer lock during publisher requests.
    let resolved = crate::hub::resolve_routed(repo, revision, config.proxy())?;
    let catalog = open_catalog(config, false)?;
    let current = destination(&catalog, config)?;
    if original.0 != current.0 || original.1 != current.1 {
        return Err(Error::new(
            "destination_changed",
            "vault or destination identity changed during source inspection",
        ));
    }
    save_choosing(&catalog, config, resolved, current, choice)
}

/// Save a review under the vault's own file profile.
#[cfg(test)]
pub(crate) fn save(
    catalog: &Catalog,
    config: &Config,
    resolved: Resolution,
    destination: (String, String, u64),
) -> Result<Proposal> {
    save_choosing(
        catalog,
        config,
        resolved,
        destination,
        &FileChoice::default(),
    )
}

pub(crate) fn save_choosing(
    catalog: &Catalog,
    config: &Config,
    mut resolved: Resolution,
    destination: (String, String, u64),
    choice: &FileChoice,
) -> Result<Proposal> {
    config.check_file_choice(choice)?;
    let (files_profile, selection) = choice.normalized(config);
    let preview = build_plan_selecting(
        &config.with_profile(files_profile.as_deref()),
        &resolved.inventory,
        destination.2,
        &selection,
    )?;
    let mut blockers = preview.blockers;
    blockers.retain(|b| *b != Blocker::LocalInventoryUntrusted);
    blockers.push(Blocker::TransferBackendUnqualified);
    blockers.sort();
    resolved.inventory.files.sort_by(|a, b| a.path.cmp(&b.path));
    resolved.inventory.license.paths.sort();
    resolved.evidence.sort_by(|a, b| a.path.cmp(&b.path));
    let review = SourceReview {
        schema_version: 1,
        domain: DOMAIN.into(),
        vault_id: destination.0,
        volume_id: destination.1,
        volume_label: preview.volume_label,
        // Equal to the preview digest for a default review.
        policy_digest: config.policy_digest_for(files_profile.as_deref(), &selection)?,
        inventory: resolved.inventory,
        evidence: resolved.evidence,
        terms_not_captured: resolved.terms_not_captured,
        selected_files: preview.selected_files,
        excluded_files: preview.excluded_files,
        payload_bytes: preview.payload_bytes,
        min_free_bytes: preview.min_free_bytes,
        workspace_bytes: None,
        blockers,
        files_profile,
        selection,
    };
    let document = serde_json::to_string(&review).map_err(|_| invalid())?;
    if document.len() > MAX_DOCUMENT_BYTES {
        return Err(Error::new(
            "proposal_too_large",
            "source review exceeds the 8 MiB catalog record limit",
        ));
    }
    let id = digest(document.as_bytes());
    // Repeated inspection retains the original decision and observation time.
    catalog
        .db
        .execute(
            "INSERT INTO proposals (id,document,observed_available_bytes) VALUES (?1,?2,?3) ON CONFLICT(id) DO NOTHING",
            params![id, document, destination.2.to_string()],
        )
        .map_err(db)?;
    load(catalog, config, &id)
}

pub(crate) fn load(catalog: &Catalog, config: &Config, id: &str) -> Result<Proposal> {
    validate_hex(id, 64)?;
    let row: Option<(String, String, i64, Option<i64>, String)> = catalog.db.query_row(
        "SELECT document,decision,created_at,decided_at,observed_available_bytes FROM proposals WHERE id=?1 AND length(CAST(document AS BLOB))<=?2 AND length(observed_available_bytes)<=20", params![id, MAX_DOCUMENT_BYTES as i64],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(db)?;
    let Some((document, decision, created_at, decided_at, available)) = row else {
        let exists: bool = catalog
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM proposals WHERE id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(db)?;
        return Err(if exists {
            invalid()
        } else {
            Error::new(
                "proposal_not_found",
                "no saved source review has this exact plan id",
            )
        });
    };
    if digest(document.as_bytes()) != id {
        return Err(invalid());
    }
    let review: SourceReview = serde_json::from_str(&document).map_err(|_| invalid())?;
    let identity = identities(catalog, config)?;
    if review.schema_version != 1
        || review.domain != DOMAIN
        || review.vault_id != identity.vault_id
        || !identity
            .volumes
            .iter()
            .any(|(v, _)| v.volume_id == review.volume_id && v.label == review.volume_label)
    {
        return Err(invalid());
    }
    // A stored profile this version does not know is an invalid review, so a
    // grant check drops its grant instead of failing the whole pass.
    if review
        .files_profile
        .as_deref()
        .is_some_and(|profile| !crate::config::is_known_profile(profile))
    {
        return Err(invalid());
    }
    let decision = Decision::parse(&decision)?;
    if (decision == Decision::Pending) != decided_at.is_none() {
        return Err(invalid());
    }
    Ok(Proposal {
        schema_version: 1,
        plan_id: id.into(),
        decision,
        created_at,
        observed_available_bytes: available.parse().map_err(|_| invalid())?,
        decided_at,
        // The same projection the review was saved under: a selected GGUF review
        // is not stale because the vault default is another profile.
        policy_current: review.policy_digest
            == config.policy_digest_for(review.files_profile.as_deref(), &review.selection)?,
        transfer_authorized: decision == Decision::Approved,
        review,
    })
}

pub fn show_proposal(config: &Config, id: &str) -> Result<Proposal> {
    load(&open_catalog(config, false)?, config, id)
}

/// Stable keyset pagination avoids loading whole evidence documents into a list.
pub fn proposals(config: &Config, after: Option<&str>, limit: u32) -> Result<ProposalPage> {
    if !(1..=100).contains(&limit) {
        return Err(Error::new(
            "invalid_page_limit",
            "proposal page limit must be 1 through 100",
        ));
    }
    if let Some(after) = after {
        validate_hex(after, 64)?;
    }
    let catalog = open_catalog(config, false)?;
    identities(&catalog, config)?;
    let ids = catalog
        .db
        .prepare("SELECT id FROM proposals WHERE id>?1 ORDER BY id LIMIT ?2")
        .map_err(db)?
        .query_map(params![after.unwrap_or(""), limit + 1], |r| {
            r.get::<_, String>(0)
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    let next_after = if ids.len() > limit as usize {
        Some(ids[limit as usize - 1].clone())
    } else {
        None
    };
    let mut proposals = Vec::new();
    for id in ids.iter().take(limit as usize) {
        let p = load(&catalog, config, id)?;
        proposals.push(ProposalSummary {
            plan_id: p.plan_id,
            repo_id: p.review.inventory.source.repo_id,
            resolved_revision: p.review.inventory.source.resolved_revision,
            payload_bytes: p.review.payload_bytes,
            decision: p.decision,
            policy_current: p.policy_current,
            blocker_count: p.review.blockers.len(),
        });
    }
    Ok(ProposalPage {
        schema_version: 1,
        proposals,
        next_after,
    })
}

pub fn decide(config: &Config, id: &str, decision: Decision) -> Result<Proposal> {
    if decision == Decision::Pending {
        return Err(Error::new(
            "invalid_decision",
            "choose approved or rejected; decisions cannot be reset to pending",
        ));
    }
    let catalog = open_catalog(config, false)?;
    let proposal = load(&catalog, config, id)?;
    if decision == Decision::Approved {
        if proposal.decision == Decision::Rejected {
            return Err(Error::new(
                "decision_conflict",
                "this exact source review already has a different final decision",
            ));
        }
        drop(catalog);
        // Approving records the grant; approving again refreshes a dropped grant.
        super::grant::record_grant(config, id)?;
        return load(&open_catalog(config, false)?, config, id);
    }
    if proposal.decision == decision {
        return Ok(proposal);
    }
    // Rejecting an approved review cancels it: the grant is dropped so no further
    // transfer starts. A copy that was already sealed stays.
    let transaction = catalog.db.unchecked_transaction().map_err(db)?;
    transaction
        .execute("DELETE FROM grants WHERE plan_id=?1", [id])
        .map_err(db)?;
    transaction
        .execute(
            "UPDATE proposals SET decision='rejected', decided_at=unixepoch()
             WHERE id=?1 AND decision IN ('pending','approved')",
            [id],
        )
        .map_err(db)?;
    transaction.commit().map_err(db)?;
    load(&catalog, config, id)
}

#[cfg(test)]
#[path = "tests/review.rs"]
mod tests;
