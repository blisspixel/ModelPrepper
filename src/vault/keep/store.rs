//! Owner-controlled queue directory. Readers see a complete old or new snapshot.
use crate::{
    Config, Error, Result,
    vault::{backup::managed_overlap, check_path, io, is_link_or_reparse, sync_directory},
    writer_lock::WriterLock,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::Path,
};

const QUEUE: &str = "modelprepper-keep-queue.json";
const LOCK: &str = "modelprepper-keep-queue.lock";
const TEMP: &str = ".modelprepper-keep-tmp-";
const LIMIT: usize = 4 * 1024 * 1024;

fn unsafe_path() -> Error {
    Error::new(
        "unsafe_vault_path",
        "keep needs a dedicated absolute directory with regular queue files",
    )
}

fn too_large() -> Error {
    Error::new("input_too_large", "keep queue exceeds 4 MiB")
}

fn regular(meta: &fs::Metadata) -> Result<()> {
    if !meta.is_file() || is_link_or_reparse(meta) {
        return Err(unsafe_path());
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(meta) != 1 {
        return Err(unsafe_path());
    }
    Ok(())
}

fn validate(cfg: &Config, dir: &Path) -> Result<()> {
    if !dir.is_absolute()
        || dir
            .to_string_lossy()
            .split(['/', '\\'])
            .any(|s| matches!(s, "." | ".."))
    {
        return Err(unsafe_path());
    }
    check_path(dir)?;
    if !fs::symlink_metadata(dir).map_err(io)?.is_dir() {
        return Err(unsafe_path());
    }
    if managed_overlap(dir, cfg)? {
        return Err(Error::new(
            "overlapping_vault_paths",
            "keep queue must be separate from the catalog, staging and volumes",
        ));
    }
    for entry in fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        // A previous writer can leave an unpublished temporary after a crash.
        // Never open, merge or remove it.
        if name != QUEUE && name != LOCK && !name.as_encoded_bytes().starts_with(TEMP.as_bytes()) {
            return Err(Error::new(
                "directory_not_empty",
                "unrelated file in keep queue directory",
            ));
        }
    }
    for name in [LOCK, QUEUE] {
        match fs::symlink_metadata(dir.join(name)) {
            Ok(meta) => {
                regular(&meta)?;
                if name == LOCK && meta.len() != 0 {
                    return Err(unsafe_path());
                }
                if meta.len() > LIMIT as u64 {
                    return Err(too_large());
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => (),
            Err(err) => return Err(io(err)),
        }
    }
    Ok(())
}

pub(super) fn read(cfg: &Config, dir: &Path) -> Result<Option<Vec<u8>>> {
    validate(cfg, dir)?;
    let file = match File::open(dir.join(QUEUE)) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(io(err)),
    };
    regular(&file.metadata().map_err(io)?)?;
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > LIMIT {
        return Err(too_large());
    }
    Ok(Some(bytes))
}

pub(super) fn update(
    cfg: &Config,
    dir: &Path,
    merge: impl FnOnce(Option<Vec<u8>>) -> Result<Vec<u8>>,
) -> Result<()> {
    validate(cfg, dir)?;
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let lock = options
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK))
        .map_err(io)?;
    regular(&lock.metadata().map_err(io)?)?;
    let _writer = WriterLock::acquire(lock).map_err(|_| {
        Error::new(
            "writer_busy",
            "another process owns the keep queue writer lock",
        )
    })?;
    let current = read(cfg, dir)?;
    let new = current.is_none();
    let bytes = merge(current)?;
    if bytes.len() > LIMIT {
        return Err(too_large());
    }
    let mut temp = tempfile::Builder::new()
        .prefix(TEMP)
        .tempfile_in(dir)
        .map_err(io)?;
    temp.write_all(&bytes).map_err(io)?;
    temp.as_file().sync_all().map_err(io)?;
    validate(cfg, dir)?;
    if new {
        temp.persist_noclobber(dir.join(QUEUE))
    } else {
        temp.persist(dir.join(QUEUE))
    }
    .map_err(|err| io(err.error))?;
    sync_directory(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn setup() -> (tempfile::TempDir, Config, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let cfg = Config::default_for(root.join("catalog"), root.join("volume"));
        let dir = root.join("queue");
        fs::create_dir(&dir).unwrap();
        (temp, cfg, dir)
    }

    #[test]
    fn preview_is_read_only_and_merge_holds_an_independent_lock() {
        let (_temp, cfg, dir) = setup();
        assert!(read(&cfg, &dir).unwrap().is_none());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        update(&cfg, &dir, |old| {
            assert!(old.is_none());
            Ok(vec![1])
        })
        .unwrap();
        update(&cfg, &dir, |old| {
            let err = update(&cfg, &dir, |_| panic!("concurrent merge")).unwrap_err();
            assert_eq!(err.code, "writer_busy");
            let mut bytes = old.unwrap();
            bytes.push(2);
            Ok(bytes)
        })
        .unwrap();
        assert_eq!(read(&cfg, &dir).unwrap(), Some(vec![1, 2]));
        assert!(!cfg.catalog_path.exists());
    }

    #[test]
    fn invalid_and_oversized_updates_preserve_existing_bytes() {
        let (_temp, cfg, dir) = setup();
        fs::write(dir.join(format!("{TEMP}abandoned")), b"ignored").unwrap();
        update(&cfg, &dir, |_| Ok(vec![1])).unwrap();
        assert!(update(&cfg, &dir, |_| Err(unsafe_path())).is_err());
        assert_eq!(
            update(&cfg, &dir, |_| Ok(vec![0; LIMIT + 1]))
                .unwrap_err()
                .code,
            "input_too_large"
        );
        assert_eq!(read(&cfg, &dir).unwrap(), Some(vec![1]));
        File::create(dir.join(QUEUE))
            .unwrap()
            .set_len(LIMIT as u64 + 1)
            .unwrap();
        assert_eq!(
            update(&cfg, &dir, |_| panic!("oversized input"))
                .unwrap_err()
                .code,
            "input_too_large"
        );
    }

    #[test]
    fn refuses_missing_shared_and_managed_directories() {
        let (_temp, mut cfg, dir) = setup();
        cfg.transfer.stage_path = Some(dir.with_file_name("stage"));
        for path in [&cfg.catalog_path, &cfg.volumes[0].path, &cfg.stage_dir()] {
            fs::create_dir_all(path).unwrap();
            assert_eq!(
                read(&cfg, path).unwrap_err().code,
                "overlapping_vault_paths"
            );
        }
        assert!(read(&cfg, Path::new("relative")).is_err());
        assert!(read(&cfg, &dir.join("missing")).is_err());
        // PathBuf::join can normalize away ".." on Windows verbatim paths.
        // Preserve the literal input that the validator must reject.
        let mut raw = dir.as_os_str().to_owned();
        raw.push(std::path::MAIN_SEPARATOR_STR);
        raw.push("..");
        raw.push(std::path::MAIN_SEPARATOR_STR);
        raw.push("queue");
        assert_eq!(
            read(&cfg, Path::new(&raw)).unwrap_err().code,
            "unsafe_vault_path"
        );
        fs::write(dir.join("unrelated"), b"private").unwrap();
        assert!(update(&cfg, &dir, |_| panic!("unrelated file")).is_err());
        assert!(!dir.join(LOCK).exists());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_directory_data_and_lock() {
        use std::os::unix::fs::symlink;
        let (_temp, cfg, dir) = setup();
        let alias = dir.with_file_name("alias");
        symlink(&dir, &alias).unwrap();
        assert!(read(&cfg, &alias).is_err());
        let other = dir.with_file_name("other");
        fs::write(&other, b"private").unwrap();
        for name in [QUEUE, LOCK] {
            symlink(&other, dir.join(name)).unwrap();
            assert!(update(&cfg, &dir, |_| panic!("linked file")).is_err());
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::hard_link(&other, dir.join(QUEUE)).unwrap();
        assert!(read(&cfg, &dir).is_err());
        assert_eq!(fs::read(other).unwrap(), b"private");
    }
}
