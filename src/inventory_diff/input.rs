//! Read only inventory claims from a local inventory or a saved resolve report.
use crate::{
    Error, Inventory, Result,
    hub::{CapturedEvidence, UncapturedTerms},
    validation::normalize_repo,
};
use serde::Deserialize;
use std::{fs, io::Read, path::Path};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_FILES: usize = 10_000;
const MAX_LICENSE_PATHS: usize = 16;

// Check the wire shape without turning supplied evidence into a verified review.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedResolution {
    schema_version: u32,
    mode: String,
    transfer_authorized: bool,
    inventory: Inventory,
    #[serde(rename = "evidence")]
    _evidence: Vec<CapturedEvidence>,
    #[serde(default, rename = "terms_not_captured")]
    _terms_not_captured: Vec<UncapturedTerms>,
    hub_repo_id: Option<String>,
    hub_created_at: Option<String>,
}

pub(super) struct Claims {
    pub inventory: Inventory,
    pub hub_repo_id: Option<String>,
    pub hub_created_at: Option<String>,
}

fn decode(bytes: &[u8]) -> Result<Claims> {
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    // Serde structs also accept positional arrays, which are not report objects.
    if !json.trim_ascii_start().starts_with(b"{") {
        return Err(Error::new("invalid_inventory", "expected a JSON object"));
    }
    if let Ok(inventory) = serde_json::from_slice::<Inventory>(json) {
        return Ok(Claims {
            inventory,
            hub_repo_id: None,
            hub_created_at: None,
        });
    }
    let report: SavedResolution = serde_json::from_slice(json).map_err(|_| {
        Error::new(
            "invalid_inventory",
            "expected an inventory or a complete resolve JSON report",
        )
    })?;
    if report.schema_version != 1 {
        return Err(Error::new(
            "unsupported_schema",
            "resolve report schema_version must be 1",
        ));
    }
    if report.mode != "resolved_inventory" || report.transfer_authorized {
        return Err(Error::new(
            "invalid_inventory",
            "expected a resolved_inventory report without transfer authorization",
        ));
    }
    crate::hub::validate_identity(
        report.hub_repo_id.as_deref(),
        report.hub_created_at.as_deref(),
    )?;
    Ok(Claims {
        inventory: report.inventory,
        hub_repo_id: report.hub_repo_id,
        hub_created_at: report.hub_created_at,
    })
}

pub(super) fn load(path: &Path) -> Result<Claims> {
    let unreadable = |e: std::io::Error| {
        Error::new(
            "filesystem_unreadable",
            format!("cannot read inventory: {e}"),
        )
    };
    let meta = fs::symlink_metadata(path).map_err(unreadable)?;
    if crate::vault::is_link_or_reparse(&meta) {
        return Err(Error::new(
            "symlink_rejected",
            "inventory must not be a symlink or reparse point",
        ));
    }
    if !meta.is_file() {
        return Err(Error::new(
            "filesystem_unreadable",
            "inventory must be a regular file",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(unreadable)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Error::new("file_too_large", "inventory exceeds 16 MiB"));
    }
    let mut claims = decode(&bytes)?;
    let inventory = &mut claims.inventory;
    if !inventory.complete {
        return Err(Error::new(
            "incomplete_inventory",
            "comparison requires complete inventories",
        ));
    }
    // Validation looks up each declared license path in the file list.
    if inventory.files.len() > MAX_FILES
        || inventory.license.paths.len() > MAX_LICENSE_PATHS
        || inventory
            .base
            .as_ref()
            .is_some_and(|base| base.license_paths.len() > MAX_LICENSE_PATHS)
    {
        return Err(Error::new(
            "invalid_inventory",
            "comparison accepts up to 10000 files and 16 license paths per source or base",
        ));
    }
    inventory.validate()?;
    inventory.source.repo_id = normalize_repo(&inventory.source.repo_id)?;
    inventory.license.paths.sort();
    if let Some(base) = &mut inventory.base {
        base.repo_id = normalize_repo(&base.repo_id)?;
        base.license_paths.sort();
    }
    Ok(claims)
}
