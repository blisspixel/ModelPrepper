//! Read-only, catalog-only evidence for an offline discovery inbox.
use super::{
    Catalog, Decision, PROVENANCE_LOCAL_BASELINE, PROVENANCE_LOCAL_UPSTREAM,
    PROVENANCE_RANGED_HTTPS, PROVENANCE_UNRECORDED, db, identities, open_catalog, review,
};
use crate::{
    Config, Error, Result,
    config::FileChoice,
    validation::{normalize_repo, validate_hex},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_REPOS: usize = 20_000;
const MAX_ROWS_PER_TABLE: usize = 10_000;
const MAX_DOCUMENT_BYTES: usize = 256 * 1024 * 1024;
const MAX_PLANS: usize = 1_000;
const MAX_SELECTIONS: usize = 4_096;

#[derive(Debug, Serialize)]
pub(crate) struct Record {
    pub(crate) resolved_revision: String,
    pub(crate) plan_id: String,
    pub(crate) review: Option<ReviewMatch>,
    pub(crate) provenance: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ReviewMatch {
    pub(crate) decision: Decision,
    pub(crate) policy_current: bool,
    pub(crate) blocker_count: usize,
    pub(crate) files_profile: Option<String>,
    pub(crate) selection: Vec<String>,
    pub(crate) payload_bytes: u64,
    pub(crate) selected_file_count: usize,
}

fn invalid() -> Error {
    Error::new(
        "invalid_catalog",
        "inconsistent discovery catalog identities",
    )
}

fn charge(left: &mut usize, amount: usize) -> Result<()> {
    *left = left.checked_sub(amount).ok_or_else(|| {
        Error::new(
            "input_too_large",
            "discovery catalog scan exceeded its limits",
        )
    })?;
    Ok(())
}

struct Custody {
    repo: String,
    revision: String,
    provenance: String,
}

fn custody(catalog: &Catalog) -> Result<BTreeMap<String, Custody>> {
    // Do not read manifests, replicas or bundle directories. Bound fields before
    // copying them out of SQLite, even when a catalog is damaged.
    let mut stmt = catalog
        .db
        .prepare(
            "SELECT CASE WHEN octet_length(plan_id)=64 THEN plan_id END,
                CASE WHEN octet_length(repo_id)<=256 THEN repo_id END,
                CASE WHEN octet_length(resolved_revision)=40 THEN resolved_revision END,
                CASE WHEN octet_length(provenance)<=64 THEN provenance END,
                EXISTS(SELECT 1 FROM volumes WHERE label=c.volume_label)
         FROM custody c",
        )
        .map_err(db)?;
    let mut rows = stmt.query([]).map_err(db)?;
    let mut remaining = MAX_ROWS_PER_TABLE;
    let mut result = BTreeMap::new();
    while let Some(row) = rows.next().map_err(db)? {
        charge(&mut remaining, 1)?;
        let raw: Option<String> = row.get(1).map_err(db)?;
        let Some(repo) = raw.as_deref().and_then(|id| normalize_repo(id).ok()) else {
            continue;
        };
        if repo.to_ascii_lowercase().starts_with("local-tools/") {
            continue;
        }
        let id: String = row.get(0).map_err(|_| invalid())?;
        let revision: String = row.get(2).map_err(|_| invalid())?;
        let provenance: String = row.get(3).map_err(|_| invalid())?;
        if !row.get::<_, bool>(4).map_err(db)?
            || !matches!(
                provenance.as_str(),
                PROVENANCE_LOCAL_UPSTREAM
                    | PROVENANCE_RANGED_HTTPS
                    | PROVENANCE_LOCAL_BASELINE
                    | PROVENANCE_UNRECORDED
            )
        {
            return Err(invalid());
        }
        validate_hex(&id, 64)?;
        validate_hex(&revision, 40)?;
        result.insert(
            id,
            Custody {
                repo,
                revision,
                provenance,
            },
        );
    }
    Ok(result)
}

/// One inspection under the writer lock. A limit error invalidates the entire
/// lookup so a truncated result cannot masquerade as an absent review.
pub(crate) fn lookup(
    config: &Config,
    repos: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<Record>>> {
    if repos.len() > MAX_REPOS {
        return Err(Error::new(
            "input_too_large",
            "too many discovery repositories",
        ));
    }
    let mut config = config.clone();
    config.inspect_only = true;
    let catalog = open_catalog(&config, false)?;
    identities(&catalog, &config)?;
    if repos.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut originals = custody(&catalog)?;
    let mut plans = MAX_PLANS;
    let mut paths = MAX_SELECTIONS;
    let mut result: BTreeMap<String, Vec<Record>> = BTreeMap::new();

    // Load one digest-checked proposal at a time. Only keep the fields needed
    // by the inbox. Never infer a grant from a decision or a seal from a review.
    let mut stmt = catalog
        .db
        .prepare(
            "SELECT CASE WHEN octet_length(id)=64 THEN id END, octet_length(document),
                octet_length(decision), octet_length(observed_available_bytes)
         FROM proposals",
        )
        .map_err(db)?;
    let mut rows = stmt.query([]).map_err(db)?;
    let mut remaining = MAX_ROWS_PER_TABLE;
    let mut bytes = MAX_DOCUMENT_BYTES;
    while let Some(row) = rows.next().map_err(db)? {
        charge(&mut remaining, 1)?;
        charge(&mut bytes, row.get::<_, u32>(1).map_err(db)? as usize)?;
        if row.get::<_, u32>(2).map_err(db)? > 8 || row.get::<_, u32>(3).map_err(db)? > 20 {
            return Err(invalid());
        }
        let id: String = row.get(0).map_err(|_| invalid())?;
        let proposal = review::load(&catalog, &config, &id)?;
        let review = proposal.review;
        let source = review.inventory.source;
        if source.endpoint != "https://huggingface.co" || source.repo_type != "model" {
            return Err(invalid());
        }
        let repo = normalize_repo(&source.repo_id)?;
        let revision = source.resolved_revision;
        validate_hex(&revision, 40)?;
        let original = originals.remove(&id);
        if let Some(copy) = &original
            && (copy.repo != repo || copy.revision != revision)
        {
            return Err(invalid());
        }
        if !repos.contains(&repo) {
            continue;
        }
        charge(&mut plans, 1)?;
        charge(&mut paths, review.selection.len())?;
        let choice = FileChoice {
            profile: review.files_profile,
            select: review.selection,
        };
        config.check_file_choice(&choice)?;
        // A stale default review did not record its historical profile.
        let files_profile = choice.profile.or_else(|| {
            proposal
                .policy_current
                .then(|| config.files.profile.clone())
        });
        result.entry(repo).or_default().push(Record {
            resolved_revision: revision,
            plan_id: id,
            provenance: original.map(|copy| copy.provenance),
            review: Some(ReviewMatch {
                decision: proposal.decision,
                policy_current: proposal.policy_current,
                blocker_count: review.blockers.len(),
                files_profile,
                selection: choice.select,
                payload_bytes: review.payload_bytes,
                selected_file_count: review.selected_files.len(),
            }),
        });
    }
    for (plan_id, copy) in originals {
        if repos.contains(&copy.repo) {
            charge(&mut plans, 1)?;
            result.entry(copy.repo).or_default().push(Record {
                resolved_revision: copy.revision,
                plan_id,
                review: None,
                provenance: Some(copy.provenance),
            });
        }
    }
    for records in result.values_mut() {
        records.sort_by(|a, b| a.plan_id.cmp(&b.plan_id));
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
