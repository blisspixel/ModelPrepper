//! Extract only the byte-verified files of a kept tool kit. The receipt
//! neither grants execution permission nor establishes publisher trust.
use super::*;
use crate::vault::{identities, io, setup::folder_identity, volume_status};

#[derive(Debug, Clone, Serialize)]
pub struct ToolRestore {
    pub preview: String,
    pub restored: bool,
    pub plan_id: String,
    pub repo_id: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub parent: PathBuf,
    pub size_bytes: u64,
    pub files: Vec<String>,
    pub provenance: &'static str,
    pub transfer_authorized: bool,
}

fn changed() -> Error {
    Error::new(
        "tool_preview_changed",
        "The vault, kit or destination changed. Preview the restore again.",
    )
}

fn not_tools() -> Error {
    Error::new(
        "not_tool_bundle",
        "Choose a local tool kit recorded by keep-tools.",
    )
}

fn occupied() -> Error {
    Error::new(
        "destination_conflict",
        "The restore folder already exists. Leave it in place and choose another parent.",
    )
}

fn checked_parent(config: &Config, parent: &Path) -> Result<PathBuf> {
    let invalid = || {
        Error::new(
            "invalid_restore_parent",
            "Choose an existing absolute folder outside the vault and downloads folders.",
        )
    };
    let text = parent.to_str().ok_or_else(invalid)?;
    if !parent.is_absolute()
        || text.chars().any(char::is_control)
        || text.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
    {
        return Err(invalid());
    }
    check_path(parent)?;
    if !parent.is_dir() {
        return Err(invalid());
    }
    let parent = adoption::checked_source(config, parent)?;
    if crate::config::paths_overlap(&parent, &config.stage_dir()) {
        return Err(invalid());
    }
    crate::filesystem::admit(&parent, crate::filesystem::Purpose::Payload)?;
    Ok(parent)
}

/// Preview a verified original. Confirming rechecks the source, creates a
/// new child of the selected parent, then rehashes its files before success.
pub fn restore_tools(
    config: &Config,
    plan_id: &str,
    parent: &Path,
    confirmation: Option<&str>,
) -> Result<ToolRestore> {
    restore_tools_with_progress(config, plan_id, parent, confirmation, |_, _| {})
}

/// Observe source checks, extraction and destination checks. This never cancels a write.
pub fn restore_tools_with_progress(
    config: &Config,
    plan_id: &str,
    parent: &Path,
    confirmation: Option<&str>,
    mut progress: impl FnMut(u64, u64),
) -> Result<ToolRestore> {
    restore_with(
        config,
        plan_id,
        parent,
        confirmation,
        |_| Ok(()),
        &mut progress,
    )
}

pub(super) fn restore_with(
    config: &Config,
    plan_id: &str,
    parent: &Path,
    confirmation: Option<&str>,
    before_file: impl Fn(&Path) -> Result<()>,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<ToolRestore> {
    crate::validation::validate_hex(plan_id, 64)?;
    let parent = checked_parent(config, parent)?;
    let parent_id = folder_identity(&parent)?;
    let catalog = open_catalog(config, false)?;
    let row = load_custody(&catalog, plan_id)?
        .ok_or_else(|| Error::new("plan_not_stored", "That kit is not in custody."))?;
    let name = row
        .repo
        .strip_prefix("local-tools/")
        .ok_or_else(not_tools)?;
    if !is_tool_kit(&row)? {
        return Err(not_tools());
    }
    let files = parse_manifest(&row.manifest)?;
    let destination = parent.join(format!("{name}-{}", &plan_id[..12]));
    check_path(&destination)?;
    if destination.try_exists().map_err(io)? {
        return Err(occupied());
    }
    let owner = identities(&catalog, config)?;
    let mut reserve = 0;
    for (_, path) in &owner.volumes {
        if path.try_exists().map_err(io)? && crate::filesystem::same_filesystem(&parent, path)? {
            reserve = config.storage.min_free_bytes;
            break;
        }
    }
    let (identity, path) = owner
        .volumes
        .into_iter()
        .find(|(id, _)| id.label == row.volume_label)
        .ok_or_else(not_tools)?;
    let volume = volume_status(identity, path)?;
    volume.require_identity(&owner.vault_id)?;
    let source = fs::canonicalize(&volume.path)
        .map_err(io)?
        .join(&row.relative);
    check_path(&source)?;
    let bundle = seal::read_published_bundle(&source.join(BUNDLE_NAME))?;
    if bundle.profile != PROVENANCE_LOCAL_BASELINE || bundle.provenance != PROVENANCE_LOCAL_BASELINE
    {
        return Err(not_tools());
    }
    check_bundle_identity(&bundle, &row, &files)?;
    let total = files.len() as u64 * if confirmation.is_some() { 3 } else { 1 };
    progress(0, total);
    let mut done = 0;
    let mut tick = || {
        done += 1;
        progress(done, total);
        Ok(())
    };
    let size_bytes = sweep_published_with(&source, &bundle.files, FilePurpose::Tool, &mut tick)?;
    let preview = digest(
        &serde_json::to_vec(&(
            "modelprepper.restore-tools.v1",
            plan_id,
            &owner.vault_id,
            &volume.volume_id,
            &source,
            &destination,
            parent_id,
            reserve,
            &files,
        ))
        .map_err(|error| Error::new("output_failed", error.to_string()))?,
    );
    let check = || {
        volume.require_identity(&owner.vault_id)?;
        check_path(&source)?;
        check_path(&parent)?;
        if folder_identity(&parent)? != parent_id {
            return Err(changed());
        }
        Ok(())
    };
    check()?;
    seal::reservation_fits(
        fs4::available_space(&parent).map_err(io)?,
        size_bytes,
        reserve,
    )?;
    if let Some(token) = confirmation {
        if token != preview {
            return Err(changed());
        }
        // Never merge with or remove an existing tree, even after interruption.
        fs::create_dir(&destination).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                occupied()
            } else {
                io(error)
            }
        })?;
        let mut copy = || -> Result<()> {
            check_path(&destination)?;
            let output_id = folder_identity(&destination)?;
            adoption::sync_dir(&parent)?;
            let check_output = || {
                check()?;
                check_path(&destination)?;
                if folder_identity(&destination)? != output_id {
                    return Err(changed());
                }
                Ok(())
            };
            let mut created = BTreeSet::new();
            for file in &files {
                before_file(&destination)?;
                check_output()?;
                seal::reservation_fits(
                    fs4::available_space(&destination).map_err(io)?,
                    file.size_bytes,
                    reserve,
                )?;
                write_file(&source, &destination, file, &mut created)?;
                tick()?;
            }
            check_output()?;
            let names = collect_payload(&destination, true, 1024)?;
            if !names.iter().eq(files.iter().map(|file| &file.path)) {
                return Err(changed());
            }
            sweep_published_with(&destination, &bundle.files, FilePurpose::Tool, &mut tick)?;
            check_output()?;
            seal::reservation_fits(fs4::available_space(&destination).map_err(io)?, 0, reserve)
        };
        copy().map_err(|error| Error::new("tool_restore_incomplete",format!(
            "Restore incomplete at {}. Do not use the partial folder. Nothing was removed. Preview again with another parent. {error}",
            destination.display()
        )))?;
    }
    Ok(ToolRestore {
        preview,
        restored: confirmation.is_some(),
        plan_id: plan_id.to_owned(),
        repo_id: row.repo,
        source,
        destination,
        parent,
        size_bytes,
        files: files.into_iter().map(|f| f.path).collect(),
        provenance: PROVENANCE_LOCAL_BASELINE,
        transfer_authorized: false,
    })
}

fn write_file(
    source: &Path,
    destination: &Path,
    file: &ManifestFile,
    created: &mut BTreeSet<PathBuf>,
) -> Result<()> {
    if !crate::verify::metadata_nofollow(source, &file.path)?
        .is_some_and(|m| m.is_file() && m.len() == file.size_bytes)
    {
        return Err(changed());
    }
    let input = File::open(crate::verify::local_path(source, &file.path)).map_err(io)?;
    let mut directory = destination.to_owned();
    let mut parts = file.path.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            break;
        }
        let next = directory.join(part);
        if created.insert(next.clone()) {
            fs::create_dir(&next).map_err(io)?;
            adoption::sync_dir(&directory)?;
        }
        check_path(&next)?;
        directory = next;
    }
    let target = crate::verify::local_path(destination, &file.path);
    let mut output = File::create_new(&target).map_err(io)?;
    let mut limited = input.take(file.size_bytes);
    if std::io::copy(&mut limited, &mut output).map_err(io)? != file.size_bytes
        || limited.into_inner().read(&mut [0]).map_err(io)? != 0
    {
        return Err(changed());
    }
    output.sync_all().map_err(io)?;
    adoption::sync_dir(&directory)
}
