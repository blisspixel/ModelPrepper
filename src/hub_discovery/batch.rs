//! A flat directory of bounded, explicitly named chronological author scans.
use super::{DiscoverySnapshot, DiscoverySort, load};
use crate::{
    Error, Result,
    validation::{normalize_repo, validate_file_path},
    vault::is_link_or_reparse,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

const MAX_ENTRIES: usize = 512;
const MAX_SCANS: usize = 64;

fn invalid(message: &str) -> Error {
    Error::new("invalid_discovery_snapshot", message)
}

fn write_failed() -> Error {
    Error::new(
        "snapshot_write_failed",
        "choose a new output directory under an existing directory",
    )
}

fn reject_link(meta: &fs::Metadata) -> Result<()> {
    if is_link_or_reparse(meta) {
        return Err(Error::new(
            "symlink_rejected",
            "scan paths cannot contain links or reparse points",
        ));
    }
    Ok(())
}

// Walk from the root, without resolving a link before we have inspected it.
fn check_directory(path: &Path, error: fn() -> Error) -> Result<()> {
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(error());
    }
    let absolute = std::path::absolute(path).map_err(|_| error())?;
    let mut current = PathBuf::new();
    for part in absolute.components() {
        current.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let meta = fs::symlink_metadata(&current).map_err(|_| error())?;
        reject_link(&meta)?;
        if !meta.is_dir() {
            return Err(error());
        }
    }
    Ok(())
}

fn input_directory(path: &Path) -> Result<()> {
    check_directory(path, || invalid("expected an existing scan directory"))?;
    match fs::symlink_metadata(path.join(".incomplete")) {
        Ok(_) => Err(invalid(
            "unfinished scan directory cannot be used as a baseline",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(invalid("cannot check scan completion marker")),
    }
}

fn filename(name: &str) -> Result<Option<(&str, DiscoverySort)>> {
    let (author, sort) = if let Some(author) = name.strip_suffix("-created.json") {
        (author, DiscoverySort::Created)
    } else if let Some(author) = name.strip_suffix("-modified.json") {
        (author, DiscoverySort::Modified)
    } else {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("-created.json") || lower.ends_with("-modified.json") {
            return Err(invalid("scan filename suffix must be lowercase"));
        }
        return Ok(None);
    };
    if author.len() > 80
        || validate_file_path(author).is_err()
        || normalize_repo(&format!("{author}/model")).is_err()
    {
        return Err(invalid("invalid author in scan filename"));
    }
    Ok(Some((author, sort)))
}

pub(crate) fn paths(directory: &Path) -> Result<Vec<PathBuf>> {
    input_directory(directory)?;
    let unreadable = |_| invalid("cannot read scan directory");
    let mut files = Vec::new();
    let mut authors = BTreeMap::new();
    for (index, entry) in fs::read_dir(directory).map_err(unreadable)?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(invalid("scan directory exceeds 512 entries"));
        }
        let entry = entry.map_err(unreadable)?;
        let meta = fs::symlink_metadata(entry.path()).map_err(unreadable)?;
        reject_link(&meta)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some((author, _)) = filename(&name)? else {
            continue;
        };
        if !meta.is_file() {
            return Err(invalid("scan must be a regular file"));
        }
        if authors
            .insert(author.to_ascii_lowercase(), author.to_owned())
            .is_some_and(|previous| previous != author)
        {
            return Err(invalid("ambiguous author spelling in scan directory"));
        }
        if files.len() == MAX_SCANS {
            return Err(invalid("scan directory exceeds 64 snapshots"));
        }
        files.push(entry.path());
    }
    if files.is_empty() {
        return Err(invalid(
            "expected AUTHOR-created.json or AUTHOR-modified.json",
        ));
    }
    files.sort();
    Ok(files)
}

pub(super) fn baseline(path: &Path) -> Result<DiscoverySnapshot> {
    let folder = path.parent().ok_or_else(|| invalid("expected scan path"))?;
    input_directory(if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    })?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| invalid("expected scan filename"))?;
    let (author, sort) = filename(name)?.ok_or_else(|| invalid("expected named scan"))?;
    let snapshot = load(path, true).map_err(|error| match error.code {
        "symlink_rejected" => error,
        _ => invalid("expected a valid chronological huggingface.co snapshot"),
    })?;
    // load(..., true) verifies the original publisher and schema/sort pairing.
    if snapshot.retrieved_at_utc.len() != 20
        || super::date::utc_day(&snapshot.retrieved_at_utc).is_none()
        || snapshot.retrieved_at_utc > super::current_utc_timestamp()
    {
        return Err(invalid("expected a valid, non-future UTC scan timestamp"));
    }
    if snapshot.sort != Some(sort)
        || snapshot.query.author.as_deref() != Some(author)
        || snapshot.query.search.is_some()
        || snapshot.query.filter.is_some()
    {
        return Err(invalid(
            "expected an author-only query matching the scan filename",
        ));
    }
    Ok(snapshot)
}

pub(super) fn validate_output(path: &Path) -> Result<()> {
    // The snapshot writer rejects dot segments and non-printable paths.
    let raw = path.to_str().ok_or_else(write_failed)?;
    if raw.chars().any(char::is_control)
        || raw
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
    {
        return Err(write_failed());
    }
    let absolute = std::path::absolute(path).map_err(|_| write_failed())?;
    let parent = absolute.parent().ok_or_else(write_failed)?;
    check_directory(parent, write_failed)?;
    // A trailing slash may cause lstat to follow a directory symlink.
    let target = parent.join(absolute.file_name().ok_or_else(write_failed)?);
    match fs::symlink_metadata(target) {
        Ok(meta) => {
            reject_link(&meta)?;
            Err(write_failed())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(write_failed()),
    }
}

pub(super) fn create_output(path: &Path) -> Result<()> {
    validate_output(path)?;
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(path);
    created.map_err(|_| write_failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    fn snapshot() -> serde_json::Value {
        json!({
            "schema_version":2, "sort":"created", "retrieved_at_utc":"2020-12-20T13:14:15Z",
            "publisher_host":"huggingface.co","network_route":"direct",
            "query":{"author":"Example","limit":10,"max_pages":2},
            "pages_fetched":1,"partial":false,"truncated_at_page_limit":false,
            "candidates":[], "ranked":false,"absence_implies_removal":false,
            "license_verified":false,"transfer_authorized":false,"network_contact":true,
            "guidance":"untrusted"
        })
    }

    #[test]
    fn exact_filenames_and_marker_bound_the_listing() {
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let scan = root.join("Example-created.json");
        fs::write(&scan, snapshot().to_string()).unwrap();
        fs::write(root.join("SHA256SUMS"), []).unwrap();
        fs::create_dir(root.join("observations")).unwrap();
        let marker = root.join(".incomplete");
        fs::write(&marker, []).unwrap();
        assert_eq!(paths(&root).unwrap_err().code, "invalid_discovery_snapshot");
        assert!(baseline(&scan).is_err());
        fs::remove_file(marker).unwrap();
        assert_eq!(paths(&root).unwrap(), std::slice::from_ref(&scan));
        assert!(!baseline(&scan).unwrap().network_contact);
        let other = root.join("Example-modified.json");
        fs::create_dir(&other).unwrap();
        assert!(paths(&root).is_err());
        fs::remove_dir(&other).unwrap();
        fs::write(&other, []).unwrap();
        assert_eq!(paths(&root).unwrap(), [scan, other]);
        fs::write(root.join("example-other-created.json"), []).unwrap();
        fs::write(root.join("Example-other-modified.json"), []).unwrap();
        assert!(paths(&root).is_err());
    }

    #[test]
    fn author_and_directory_limits_are_inclusive() {
        for author in [
            "",
            "a/b",
            "a\\b",
            ".a",
            "a.",
            "a..b",
            "a+b",
            "a b",
            "CON",
            &"a".repeat(81),
        ] {
            assert!(filename(&format!("{author}-created.json")).is_err());
        }
        assert!(filename("abc-CREATED.JSON").is_err());
        assert!(
            filename(&format!("{}-modified.json", "a".repeat(80)))
                .unwrap()
                .is_some()
        );
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert!(paths(&root).is_err());
        for i in 0..MAX_SCANS {
            fs::write(root.join(format!("a_{i}-modified.json")), []).unwrap();
        }
        let extra = root.join("b-created.json");
        fs::write(&extra, []).unwrap();
        assert!(paths(&root).is_err());
        fs::remove_file(extra).unwrap();
        for i in MAX_SCANS..MAX_ENTRIES {
            fs::write(root.join(format!("{i}.txt")), []).unwrap();
        }
        assert_eq!(paths(&root).unwrap().len(), MAX_SCANS);
        fs::write(root.join("one-more.txt"), []).unwrap();
        assert!(paths(&root).is_err());
    }

    #[test]
    fn preflight_rejects_mismatched_or_unsupported_queries_and_dates() {
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("Example-created.json");
        for (key, value) in [
            ("sort", json!("modified")),
            ("publisher_host", json!("other.invalid")),
            ("retrieved_at_utc", json!("2020-01-01T01:02:03.0Z")),
            ("retrieved_at_utc", json!("2020-02-30T01:02:03Z")),
            ("retrieved_at_utc", json!("9999-12-31T23:59:59Z")),
        ] {
            let mut value_to_write = snapshot();
            value_to_write[key] = value;
            fs::write(&file, value_to_write.to_string()).unwrap();
            assert_eq!(
                baseline(&file).unwrap_err().code,
                "invalid_discovery_snapshot"
            );
        }
        for key in ["author", "search", "filter"] {
            let mut data = snapshot();
            data["query"][key] = "example".into();
            fs::write(&file, data.to_string()).unwrap();
            assert!(baseline(&file).is_err());
        }
        assert!(baseline(&root.join("other.json")).is_err());
    }

    #[test]
    fn preview_does_not_create_and_execution_is_exclusive() {
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let next = root.join("next");
        validate_output(&next).unwrap();
        assert!(!next.exists());
        assert!(create_output(&next.join("sub")).is_err());
        assert!(validate_output(&root.join("bad\npath")).is_err());
        assert!(validate_output(Path::new("../next")).is_err());
        assert!(paths(&root.join("absent")).is_err());
        create_output(&next).unwrap();
        assert_eq!(next.read_dir().unwrap().count(), 0);
        assert_eq!(
            create_output(&next).unwrap_err().code,
            "snapshot_write_failed"
        );
        let regular = next.join("file");
        fs::write(&regular, b"keep").unwrap();
        assert!(paths(&regular).is_err());
        assert!(create_output(&regular.join("sub")).is_err());
        assert_eq!(fs::read(regular).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn recheck_links_and_names_after_listing_or_preview() {
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let scan = root.join("Example-created.json");
        fs::write(&scan, snapshot().to_string()).unwrap();
        let listed = paths(&root).unwrap().pop().unwrap();
        fs::rename(&scan, root.join("moved")).unwrap();
        symlink(root.join("moved"), &scan).unwrap();
        assert_eq!(baseline(&listed).unwrap_err().code, "symlink_rejected");
        assert_eq!(paths(&root).unwrap_err().code, "symlink_rejected");
        fs::remove_file(&scan).unwrap();
        let target = root.join("new");
        validate_output(&target).unwrap();
        symlink(&root, &target).unwrap();
        assert_eq!(create_output(&target).unwrap_err().code, "symlink_rejected");
        assert_eq!(
            create_output(&root.join("new/")).unwrap_err().code,
            "symlink_rejected"
        );
        assert_eq!(paths(&target).unwrap_err().code, "symlink_rejected");
        assert_eq!(
            create_output(&target.join("foo")).unwrap_err().code,
            "symlink_rejected"
        );
        fs::remove_file(&target).unwrap();
        let invalid = root.join(std::ffi::OsStr::from_bytes(b"\xff-created.json"));
        assert!(filename(&invalid.file_name().unwrap().to_string_lossy()).is_err());
        assert!(validate_output(&invalid).is_err());
    }
}
