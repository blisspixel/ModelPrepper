//! Bind preserved model plans to exact kept tool sets and report saved,
//! verified, and tested states separately. No files are executed and no
//! publisher is contacted.
use super::{Catalog, open_catalog, restore};
use crate::{Config, Error, Result, validation::validate_hex};
use rusqlite::params;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ToolLinkChange {
    pub schema_version: u32,
    pub action: &'static str,
    pub model_plan_id: String,
    pub model_repo_id: String,
    pub tool_plan_id: String,
    pub tool_repo_id: String,
    pub note: String,
    pub saved: bool,
    pub verified: bool,
    pub tested: &'static str,
    pub network_contact: bool,
    pub executed: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ToolDependency {
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub volume_label: String,
    pub replica_count: u64,
    pub saved: bool,
    pub verification: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PlanToolLink {
    pub model: ToolDependency,
    pub tools: ToolDependency,
    pub note: String,
    pub tested: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ToolLinksReport {
    pub schema_version: u32,
    pub verified_requested: bool,
    pub all_verified: Option<bool>,
    pub links: Vec<PlanToolLink>,
    pub unlinked_models: Vec<super::PreservedCopy>,
    pub unlinked_tool_sets: Vec<super::PreservedCopy>,
    pub network_contact: bool,
    pub executed: bool,
    pub transfer_authorized: bool,
}

fn validate_note(note: Option<&str>) -> Result<String> {
    let trimmed = note.unwrap_or("").trim();
    if trimmed.len() > 200 || trimmed.chars().any(char::is_control) {
        return Err(Error::new(
            "invalid_tool_link_note",
            "A tool link note must be at most 200 characters with no control characters.",
        ));
    }
    Ok(trimmed.to_owned())
}

fn replica_count(catalog: &Catalog, plan_id: &str) -> Result<u64> {
    let count: i64 = catalog
        .db
        .query_row(
            "SELECT COUNT(*) FROM replicas WHERE plan_id=?1",
            params![plan_id],
            |row| row.get(0),
        )
        .map_err(super::db)?;
    u64::try_from(count).map_err(|_| Error::new("invalid_catalog", "negative replica count"))
}

/// Link an exact preserved model plan to an exact kept tool set.
pub fn link_tools(
    config: &Config,
    model_plan_id: &str,
    tool_plan_id: &str,
    note: Option<&str>,
) -> Result<ToolLinkChange> {
    validate_hex(model_plan_id, 64)?;
    validate_hex(tool_plan_id, 64)?;
    if model_plan_id == tool_plan_id {
        return Err(Error::new(
            "same_plan_id",
            "Choose a preserved model plan and a separate kept tool set.",
        ));
    }
    let requested_note = note.map(|value| validate_note(Some(value))).transpose()?;
    let catalog = open_catalog(config, false)?;
    let model = restore::load_custody(&catalog, model_plan_id)?
        .ok_or_else(|| Error::new("plan_not_stored", "That model plan is not in custody."))?;
    if model.repo.starts_with("local-tools/") {
        return Err(Error::new(
            "not_model_bundle",
            "Choose a preserved model plan, not a local tool kit.",
        ));
    }
    let tools = restore::load_custody(&catalog, tool_plan_id)?.ok_or_else(|| {
        Error::new(
            "tool_plan_not_stored",
            "That tool set plan is not in custody.",
        )
    })?;
    if !restore::is_tool_kit(&tools)? {
        return Err(Error::new(
            "not_tool_bundle",
            "Choose a local tool kit recorded by keep-tools.",
        ));
    }
    let note = match requested_note {
        Some(value) => {
            catalog
                .db
                .execute(
                    "INSERT INTO plan_tool_links (model_plan_id, tool_plan_id, note)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(model_plan_id, tool_plan_id) DO UPDATE SET note = excluded.note",
                    params![model_plan_id, tool_plan_id, value],
                )
                .map_err(super::db)?;
            value
        }
        None => {
            catalog
                .db
                .execute(
                    "INSERT INTO plan_tool_links (model_plan_id, tool_plan_id, note)
                     VALUES (?1, ?2, '')
                     ON CONFLICT(model_plan_id, tool_plan_id) DO NOTHING",
                    params![model_plan_id, tool_plan_id],
                )
                .map_err(super::db)?;
            catalog
                .db
                .query_row(
                    "SELECT note FROM plan_tool_links WHERE model_plan_id=?1 AND tool_plan_id=?2",
                    params![model_plan_id, tool_plan_id],
                    |row| row.get(0),
                )
                .map_err(super::db)?
        }
    };
    Ok(ToolLinkChange {
        schema_version: 1,
        action: "linked",
        model_plan_id: model.plan_id,
        model_repo_id: model.repo,
        tool_plan_id: tools.plan_id,
        tool_repo_id: tools.repo,
        note,
        saved: true,
        verified: false,
        tested: "untested",
        network_contact: false,
        executed: false,
        transfer_authorized: false,
    })
}

/// Remove an existing link between a model plan and a kept tool set.
pub fn unlink_tools(
    config: &Config,
    model_plan_id: &str,
    tool_plan_id: &str,
) -> Result<ToolLinkChange> {
    validate_hex(model_plan_id, 64)?;
    validate_hex(tool_plan_id, 64)?;
    let catalog = open_catalog(config, false)?;
    let existing: Option<(String, String, String)> = catalog
        .db
        .query_row(
            "SELECT m.repo_id, t.repo_id, l.note
             FROM plan_tool_links l
             JOIN custody m ON m.plan_id = l.model_plan_id
             JOIN custody t ON t.plan_id = l.tool_plan_id
             WHERE l.model_plan_id=?1 AND l.tool_plan_id=?2",
            params![model_plan_id, tool_plan_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map(Some)
        .or_else(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(super::db(other)),
        })?;
    let Some((model_repo_id, tool_repo_id, note)) = existing else {
        return Err(Error::new(
            "tool_link_not_found",
            "That model plan is not linked to that tool set.",
        ));
    };
    catalog
        .db
        .execute(
            "DELETE FROM plan_tool_links WHERE model_plan_id=?1 AND tool_plan_id=?2",
            params![model_plan_id, tool_plan_id],
        )
        .map_err(super::db)?;
    Ok(ToolLinkChange {
        schema_version: 1,
        action: "unlinked",
        model_plan_id: model_plan_id.to_owned(),
        model_repo_id,
        tool_plan_id: tool_plan_id.to_owned(),
        tool_repo_id,
        note,
        saved: false,
        verified: false,
        tested: "untested",
        network_contact: false,
        executed: false,
        transfer_authorized: false,
    })
}

struct StoredLink {
    model: ToolDependency,
    tools: ToolDependency,
    note: String,
}

fn verify_dependency(config: &Config, plan_id: &str) -> Result<(&'static str, Option<String>)> {
    match restore::verify_sealed(config, plan_id) {
        Ok(report) if report.matched => Ok(("verified", None)),
        Ok(report) if report.volume_state != "mounted" => Ok((
            "offline",
            Some(format!("volume state: {}", report.volume_state)),
        )),
        Ok(_) => Ok((
            "damaged",
            Some("one or more sealed files failed verification".into()),
        )),
        Err(error) if error.code == "writer_busy" => Err(error),
        Err(error)
            if matches!(
                error.code,
                "volume_unavailable" | "volume_identity_mismatch" | "volume_identity_missing"
            ) =>
        {
            Ok(("offline", Some(error.to_string())))
        }
        Err(error) => Ok(("damaged", Some(error.to_string()))),
    }
}

/// Inspect linked model plans and tool sets. Passing `verify = true` hashes
/// each linked model and tool set independently on disk.
pub fn tool_links(
    config: &Config,
    plan_filter: Option<&str>,
    verify: bool,
) -> Result<ToolLinksReport> {
    if let Some(plan_id) = plan_filter {
        validate_hex(plan_id, 64)?;
    }
    let catalog = open_catalog(config, false)?;
    if let Some(plan_id) = plan_filter
        && restore::load_custody(&catalog, plan_id)?.is_none()
    {
        return Err(Error::new(
            "plan_not_stored",
            "That plan is not in custody.",
        ));
    }
    let pairs: Vec<(String, String, String)> = {
        let mut stmt = if plan_filter.is_some() {
            catalog
                .db
                .prepare(
                    "SELECT model_plan_id, tool_plan_id, note
                     FROM plan_tool_links
                     WHERE model_plan_id=?1 OR tool_plan_id=?1
                     ORDER BY model_plan_id, tool_plan_id",
                )
                .map_err(super::db)?
        } else {
            catalog
                .db
                .prepare(
                    "SELECT model_plan_id, tool_plan_id, note
                     FROM plan_tool_links
                     ORDER BY model_plan_id, tool_plan_id",
                )
                .map_err(super::db)?
        };
        if let Some(plan_id) = plan_filter {
            stmt.query_map(params![plan_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(super::db)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(super::db)?
        } else {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .map_err(super::db)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(super::db)?
        }
    };

    let mut stored = Vec::with_capacity(pairs.len());
    for (m_id, t_id, note) in pairs {
        validate_hex(&m_id, 64)?;
        validate_hex(&t_id, 64)?;
        let m = restore::load_custody(&catalog, &m_id)?
            .ok_or_else(|| Error::new("invalid_catalog", "linked model plan missing"))?;
        let t = restore::load_custody(&catalog, &t_id)?
            .ok_or_else(|| Error::new("invalid_catalog", "linked tool plan missing"))?;
        let m_replicas = replica_count(&catalog, &m_id)?;
        let t_replicas = replica_count(&catalog, &t_id)?;
        stored.push(StoredLink {
            model: ToolDependency {
                plan_id: m.plan_id,
                repo_id: m.repo,
                resolved_revision: m.revision,
                provenance: m.provenance,
                volume_label: m.volume_label,
                replica_count: m_replicas,
                saved: true,
                verification: "unchecked",
                verification_detail: None,
            },
            tools: ToolDependency {
                plan_id: t.plan_id,
                repo_id: t.repo,
                resolved_revision: t.revision,
                provenance: t.provenance,
                volume_label: t.volume_label,
                replica_count: t_replicas,
                saved: true,
                verification: "unchecked",
                verification_detail: None,
            },
            note,
        });
    }
    // Only the requested plan can be a gap in a filtered report. A linked
    // counterpart may have other associations outside this view.
    let linked: std::collections::BTreeSet<_> = stored
        .iter()
        .flat_map(|pair| [pair.model.plan_id.as_str(), pair.tools.plan_id.as_str()])
        .collect();
    let (unlinked_tool_sets, unlinked_models) = super::preserved_copies(&catalog, plan_filter)?
        .into_iter()
        .filter(|copy| !linked.contains(copy.plan_id.as_str()))
        .partition(|copy| copy.repo_id.starts_with("local-tools/"));
    // Release the catalog writer lock before hashing files on disk.
    drop(catalog);

    let mut verified_cache: BTreeMap<String, (&'static str, Option<String>)> = BTreeMap::new();
    let mut links = Vec::with_capacity(stored.len());
    let mut all_ok = true;
    for mut item in stored {
        if verify {
            let (m_state, m_detail) = if let Some(cached) = verified_cache.get(&item.model.plan_id)
            {
                cached.clone()
            } else {
                let checked = verify_dependency(config, &item.model.plan_id)?;
                verified_cache.insert(item.model.plan_id.clone(), checked.clone());
                checked
            };
            item.model.verification = m_state;
            item.model.verification_detail = m_detail;

            let (t_state, t_detail) = if let Some(cached) = verified_cache.get(&item.tools.plan_id)
            {
                cached.clone()
            } else {
                let checked = verify_dependency(config, &item.tools.plan_id)?;
                verified_cache.insert(item.tools.plan_id.clone(), checked.clone());
                checked
            };
            item.tools.verification = t_state;
            item.tools.verification_detail = t_detail;

            if m_state != "verified" || t_state != "verified" {
                all_ok = false;
            }
        }
        links.push(PlanToolLink {
            model: item.model,
            tools: item.tools,
            note: item.note,
            tested: "untested",
        });
    }

    Ok(ToolLinksReport {
        schema_version: 1,
        verified_requested: verify,
        all_verified: (verify && !links.is_empty()).then_some(all_ok),
        links,
        unlinked_models,
        unlinked_tool_sets,
        network_contact: false,
        executed: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{import_baseline, initialize, keep_tools, locate};
    use std::fs;
    use tempfile::TempDir;

    fn vault_with_model_and_tools() -> (TempDir, Config, String, String, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let config_path = root.join("config.toml");
        let mut config = Config::default_for("catalog".into(), "models".into());
        config.storage.min_free_bytes = 1_000_000;
        fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
        let config = locate(&config, &config_path).unwrap();
        initialize(&config).unwrap();

        let model_src = root.join("model-src");
        fs::create_dir(&model_src).unwrap();
        fs::write(model_src.join("model.gguf"), b"gguf-bytes").unwrap();
        let model = import_baseline(
            &config,
            &model_src,
            "example/small-gguf",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        let tool_src = root.join("tool-src");
        fs::create_dir(&tool_src).unwrap();
        fs::write(tool_src.join("llama-cli"), b"runtime-bytes").unwrap();
        let preview = keep_tools(&config, &tool_src, "llama-cpu", None).unwrap();
        let kept = keep_tools(&config, &tool_src, "llama-cpu", Some(&preview.preview)).unwrap();

        (dir, config, model.plan_id, kept.plan_id, root)
    }

    #[test]
    fn link_tools_separates_saved_verified_and_tested_and_detects_independent_damage() {
        let (_dir, config, model_id, tool_id, _root) = vault_with_model_and_tools();

        // Empty tool-links --verify never reports all_verified = Some(true).
        let empty = tool_links(&config, Some(&model_id), true).unwrap();
        assert!(empty.links.is_empty());
        assert_eq!(empty.all_verified, None);

        let linked = link_tools(&config, &model_id, &tool_id, Some("CPU fallback")).unwrap();
        assert_eq!(linked.action, "linked");
        assert!(linked.saved);
        assert!(!linked.verified);
        assert_eq!(linked.tested, "untested");
        assert!(!linked.network_contact);
        assert!(!linked.executed);
        assert!(!linked.transfer_authorized);

        // Re-linking without --note preserves the existing note.
        let preserved = link_tools(&config, &model_id, &tool_id, None).unwrap();
        assert_eq!(preserved.note, "CPU fallback");

        // Filtering by either model_plan_id or tool_plan_id returns the link.
        assert_eq!(
            tool_links(&config, Some(&tool_id), false)
                .unwrap()
                .links
                .len(),
            1
        );

        // Catalog-only listing leaves verification unchecked and tested untested.
        let unchecked = tool_links(&config, Some(&model_id), false).unwrap();
        assert!(!unchecked.verified_requested);
        assert_eq!(unchecked.all_verified, None);
        assert_eq!(unchecked.links.len(), 1);
        assert!(unchecked.links[0].model.saved);
        assert_eq!(unchecked.links[0].model.verification, "unchecked");
        assert!(unchecked.links[0].tools.saved);
        assert_eq!(unchecked.links[0].tools.verification, "unchecked");
        assert_eq!(unchecked.links[0].tested, "untested");
        assert_eq!(unchecked.links[0].note, "CPU fallback");

        // Updating the note is idempotent.
        let updated = link_tools(&config, &model_id, &tool_id, Some("CPU runtime v1")).unwrap();
        assert_eq!(updated.note, "CPU runtime v1");
        assert_eq!(tool_links(&config, None, false).unwrap().links.len(), 1);

        // Verification hashes both independently and still keeps tested = untested.
        let verified = tool_links(&config, Some(&model_id), true).unwrap();
        assert!(verified.verified_requested);
        assert_eq!(verified.all_verified, Some(true));
        assert_eq!(verified.links[0].model.verification, "verified");
        assert_eq!(verified.links[0].tools.verification, "verified");
        assert_eq!(verified.links[0].tested, "untested");

        // Damaging only the tool bundle marks tools damaged while model stays verified.
        let tool_file = config.volumes[0]
            .path
            .join("preserved/local-tools/llama-cpu")
            .join(&verified.links[0].tools.resolved_revision)
            .join("llama-cli");
        fs::write(&tool_file, b"tampered-runtime").unwrap();

        let damaged = tool_links(&config, Some(&model_id), true).unwrap();
        assert_eq!(damaged.all_verified, Some(false));
        assert_eq!(damaged.links[0].model.verification, "verified");
        assert_eq!(damaged.links[0].tools.verification, "damaged");
        assert!(damaged.links[0].tools.verification_detail.is_some());
        assert_eq!(damaged.links[0].tested, "untested");

        // Unlinking removes the association without deleting custody.
        let unlinked = unlink_tools(&config, &model_id, &tool_id).unwrap();
        assert_eq!(unlinked.action, "unlinked");
        assert!(tool_links(&config, None, false).unwrap().links.is_empty());
        assert_eq!(
            unlink_tools(&config, &model_id, &tool_id).unwrap_err().code,
            "tool_link_not_found"
        );
    }

    #[test]
    fn link_tools_refuses_swapped_roles_invalid_notes_and_missing_plans() {
        let (_dir, config, model_id, tool_id, _root) = vault_with_model_and_tools();
        let missing = "a".repeat(64);

        assert_eq!(
            link_tools(&config, &model_id, &model_id, None)
                .unwrap_err()
                .code,
            "same_plan_id"
        );
        assert_eq!(
            link_tools(&config, &tool_id, &model_id, None)
                .unwrap_err()
                .code,
            "not_model_bundle"
        );
        assert_eq!(
            link_tools(&config, &model_id, &missing, None)
                .unwrap_err()
                .code,
            "tool_plan_not_stored"
        );
        assert_eq!(
            link_tools(&config, &missing, &tool_id, None)
                .unwrap_err()
                .code,
            "plan_not_stored"
        );
        assert_eq!(
            link_tools(&config, &model_id, &tool_id, Some("bad\nnote"))
                .unwrap_err()
                .code,
            "invalid_tool_link_note"
        );
        let too_long = "x".repeat(201);
        assert_eq!(
            link_tools(&config, &model_id, &tool_id, Some(&too_long))
                .unwrap_err()
                .code,
            "invalid_tool_link_note"
        );
        assert_eq!(
            tool_links(&config, Some(&missing), false).unwrap_err().code,
            "plan_not_stored"
        );
    }
}
