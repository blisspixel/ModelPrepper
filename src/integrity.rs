//! Upstream Git blob identities are hashes of an object header and its bytes.
use crate::{
    Error, Result,
    inventory::{HashAlgorithm, SourceFile},
};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use std::io::Read;

pub(crate) fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

/// Streams without buffering a model in memory; always computes a local SHA-256
/// and computes the Git blob SHA-1 only when the upstream identity is `git_sha1`.
pub fn verify_reader(mut reader: impl Read, file: &SourceFile) -> Result<String> {
    let expected = file
        .upstream_hash
        .as_ref()
        .ok_or_else(|| Error::new("missing_hash", "upstream file identity is required"))?;
    let mut sha256 = Sha256::new();
    let mut git = (expected.algorithm == HashAlgorithm::GitSha1).then(|| {
        let mut hasher = Sha1::new();
        hasher.update(format!("blob {}\0", file.size_bytes).as_bytes());
        hasher
    });
    let mut count = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let length = reader
            .read(&mut buffer)
            .map_err(|_| Error::new("read_failed", "could not read file bytes"))?;
        if length == 0 {
            break;
        }
        count = count
            .checked_add(length as u64)
            .ok_or_else(|| Error::new("size_mismatch", "file exceeds expected length"))?;
        if count > file.size_bytes {
            return Err(Error::new("size_mismatch", "file exceeds expected length"));
        }
        sha256.update(&buffer[..length]);
        if let Some(hasher) = git.as_mut() {
            hasher.update(&buffer[..length]);
        }
    }
    if count != file.size_bytes {
        return Err(Error::new("size_mismatch", "file is shorter than expected"));
    }
    let local = hex(&sha256.finalize());
    let identity = match expected.algorithm {
        HashAlgorithm::Sha256 => local.clone(),
        HashAlgorithm::GitSha1 => hex(&git
            .expect("git sha1 hasher initialized for git_sha1 identity")
            .finalize()),
    };
    if identity != expected.value {
        return Err(Error::new(
            "hash_mismatch",
            "file bytes do not match upstream identity",
        ));
    }
    Ok(local)
}

/// Raw SHA-256, SHA-512 (FIPS 180-4 / CNSA 2.0 archival integrity), and
/// optional Git blob SHA-1 of exactly `size` bytes.
/// Reads at most 64 KiB at a time and reports each chunk so multi-gigabyte
/// files stay at disk speed without being buffered whole.
pub struct StreamedHash {
    pub sha256: String,
    pub sha512: String,
    pub git_sha1: Option<String>,
}

pub fn hash_exact(
    mut reader: impl Read,
    size: u64,
    algorithm: HashAlgorithm,
    mut progress: impl FnMut(u64),
) -> Result<StreamedHash> {
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut git = (algorithm == HashAlgorithm::GitSha1).then(|| {
        let mut hasher = Sha1::new();
        hasher.update(format!("blob {size}\0").as_bytes());
        hasher
    });
    let mut count = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    while count < size {
        let requested = (size - count).min(buffer.len() as u64) as usize;
        let length = reader
            .read(&mut buffer[..requested])
            .map_err(|_| Error::new("read_failed", "could not read file bytes"))?;
        if length == 0 {
            return Err(Error::new("size_mismatch", "file is shorter than expected"));
        }
        count += length as u64;
        sha256.update(&buffer[..length]);
        sha512.update(&buffer[..length]);
        if let Some(hasher) = git.as_mut() {
            hasher.update(&buffer[..length]);
        }
        progress(count);
    }
    let mut extra = [0_u8; 1];
    let extra_len = reader
        .read(&mut extra)
        .map_err(|_| Error::new("read_failed", "could not read file bytes"))?;
    if extra_len != 0 {
        return Err(Error::new("size_mismatch", "file exceeds expected length"));
    }
    progress(count);
    Ok(StreamedHash {
        sha256: hex(&sha256.finalize()),
        sha512: hex(&sha512.finalize()),
        git_sha1: git.map(|hasher| hex(&hasher.finalize())),
    })
}

const LFS_POINTER_LIMIT: u64 = 1024;

/// A source archive may contain Git LFS references instead of payloads.
/// Inspect only small files and hash the very same bytes without reopening.
/// Generic custody verification still accepts arbitrary original bytes.
pub(crate) fn hash_retained_payload(
    reader: impl Read,
    size: u64,
    path: &str,
) -> Result<StreamedHash> {
    if size > LFS_POINTER_LIMIT {
        return hash_exact(reader, size, HashAlgorithm::Sha256, |_| {});
    }
    let mut bytes = Vec::with_capacity(size as usize + 1);
    reader
        .take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::new("read_failed", "could not read file bytes"))?;
    let hashed = hash_exact(bytes.as_slice(), size, HashAlgorithm::Sha256, |_| {})?;
    if git_lfs_pointer(&bytes) {
        return Err(Error::new(
            "git_lfs_pointer",
            format!(
                "{path} is a Git LFS pointer. Obtain the actual file from a trusted source and check its identity."
            ),
        ));
    }
    Ok(hashed)
}

fn git_lfs_pointer(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut lines = text.lines();
    if !matches!(
        lines.next(),
        Some(
            "version https://git-lfs.github.com/spec/v1"
                | "version https://hawser.github.com/spec/v1"
        )
    ) {
        return false;
    }
    let mut body = lines.skip_while(|line| line.starts_with("ext-"));
    let Some(oid) = body
        .next()
        .and_then(|line| line.strip_prefix("oid sha256:"))
    else {
        return false;
    };
    let Some(size) = body.next().and_then(|line| line.strip_prefix("size ")) else {
        return false;
    };
    oid.len() == 64
        && oid.bytes().all(|c| c.is_ascii_hexdigit())
        && !size.is_empty()
        && size.bytes().all(|c| c.is_ascii_digit())
        && body.next().is_none()
}

/// Run a pure read/hash step over `items` using at most `max_workers` scoped
/// threads, preserving exact input order and returning the first error in order.
pub(crate) fn map_bounded<T, R, E>(
    items: &[T],
    max_workers: usize,
    f: impl Fn(&T) -> std::result::Result<R, E> + Sync,
) -> std::result::Result<Vec<R>, E>
where
    T: Sync,
    R: Send,
    E: Send,
{
    if items.len() < 2 || max_workers <= 1 {
        return items.iter().map(f).collect();
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(max_workers)
        .min(items.len());
    if workers <= 1 {
        return items.iter().map(f).collect();
    }
    let chunk_size = items.len().div_ceil(workers);
    let mut results = Vec::with_capacity(items.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|chunk| scope.spawn(|| chunk.iter().map(&f).collect::<Vec<_>>()))
            .collect();
        for handle in handles {
            let chunk_results = handle.join().expect("worker thread panicked");
            for item in chunk_results {
                results.push(item?);
            }
        }
        Ok(results)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{Role, UpstreamHash};

    #[test]
    fn git_lfs_pointer_requires_a_complete_small_reference() {
        let oid = "a".repeat(64);
        let pointer =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 4541234\n");
        let check = |bytes: &[u8]| hash_retained_payload(bytes, bytes.len() as u64, "file");
        for text in [
            pointer.clone(),
            pointer.trim_end().to_owned(),
            pointer.replace('\n', "\r\n"),
            pointer.replace("oid sha256:", "ext-0-foo sha256:test\noid sha256:"),
        ] {
            assert_eq!(
                check(text.as_bytes()).err().unwrap().code,
                "git_lfs_pointer"
            );
        }
        for text in [
            format!("Example:\n{pointer}"),
            format!("{pointer}More notes\n"),
            pointer.replace(&oid, "123"),
            pointer.replace("4541234", "none"),
            pointer.replace(
                "oid sha256:",
                &format!("ext-0-foo {}\noid sha256:", "x".repeat(1024)),
            ),
        ] {
            assert_eq!(
                check(text.as_bytes()).unwrap().sha256,
                crate::plan::digest(text.as_bytes())
            );
        }
        assert!(check(&[0xff; 16]).is_ok());
        for expected in [pointer.len() - 1, pointer.len() + 1] {
            let err = hash_retained_payload(pointer.as_bytes(), expected as u64, "file")
                .err()
                .unwrap();
            assert_eq!(err.code, "size_mismatch");
        }
    }

    #[test]
    fn map_bounded_preserves_order_and_first_error() {
        let items = [1u32, 2, 3, 4, 5, 6];
        let doubled = map_bounded(&items, 4, |n| Ok::<u32, &'static str>(n * 2)).unwrap();
        assert_eq!(doubled, vec![2, 4, 6, 8, 10, 12]);
        let seq = map_bounded(&items, 1, |n| Ok::<u32, &'static str>(n + 1)).unwrap();
        assert_eq!(seq, vec![2, 3, 4, 5, 6, 7]);
        let err = map_bounded(&items, 4, |n| {
            if *n == 3 {
                Err("third")
            } else if *n == 5 {
                Err("fifth")
            } else {
                Ok(*n)
            }
        })
        .unwrap_err();
        assert_eq!(err, "third");
    }

    #[test]
    fn hash_exact_omits_git_sha1_for_sha256_identity() {
        let bytes = b"safetensors payload";
        let sha_only = hash_exact(
            bytes.as_slice(),
            bytes.len() as u64,
            HashAlgorithm::Sha256,
            |_| {},
        )
        .unwrap();
        assert_eq!(sha_only.sha256.len(), 64);
        assert_eq!(sha_only.sha512.len(), 128);
        assert!(sha_only.git_sha1.is_none());

        let with_git = hash_exact(
            bytes.as_slice(),
            bytes.len() as u64,
            HashAlgorithm::GitSha1,
            |_| {},
        )
        .unwrap();
        assert_eq!(with_git.sha256, sha_only.sha256);
        let git = with_git.git_sha1.expect("git_sha1 computed when requested");
        assert_eq!(git.len(), 40);

        let sha_file = SourceFile {
            path: "model.safetensors".into(),
            size_bytes: bytes.len() as u64,
            upstream_hash: Some(UpstreamHash {
                algorithm: HashAlgorithm::Sha256,
                value: sha_only.sha256.clone(),
            }),
            role: Role::Weight,
            required: true,
        };
        assert_eq!(
            verify_reader(bytes.as_slice(), &sha_file).unwrap(),
            sha_only.sha256
        );

        let git_file = SourceFile {
            path: "config.json".into(),
            size_bytes: bytes.len() as u64,
            upstream_hash: Some(UpstreamHash {
                algorithm: HashAlgorithm::GitSha1,
                value: git,
            }),
            role: Role::Config,
            required: true,
        };
        assert_eq!(
            verify_reader(bytes.as_slice(), &git_file).unwrap(),
            sha_only.sha256
        );
    }
}
