//! Pure-Rust Reed-Solomon parity sidecars over GF(2^8) for single-drive recovery.
//! Stores `.modelprepper-parity.bin` beside `modelprepper-bundle.json` without
//! modifying the portable bundle manifest or ordinary model files.
use super::{
    adoption, check_path, db, identities, is_link_or_reparse, open_catalog, report,
    scrub::{record_verification, validated_bundle_dir, verify_copy_dir_with_manifest},
    seal,
    watch::unix_now,
};
use crate::{Config, Error, Result, integrity::hex, verify};
use rusqlite::OptionalExtension;
use serde::Serialize;
use sha2::{Digest, Sha256, Sha512};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const PARITY_SIDECAR: &str = ".modelprepper-parity.bin";
pub const PARITY_TMP: &str = ".modelprepper-parity.tmp";
const MAGIC: &[u8; 8] = b"MPPAR001";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 98;
const DIGEST_LEN: usize = 32;
const MAX_K: usize = 16;
const MAX_M: usize = 8;
const MIN_SHARD_BYTES: usize = 256;
const DEFAULT_MAX_SHARD_BYTES: usize = 65_536;
const MAX_SHARD_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOTAL_SHARDS: u64 = 1_048_576;

/// GF(2^8) tables with primitive polynomial 0x11D (x^8 + x^4 + x^3 + x^2 + 1).
const fn build_gf_tables() -> ([u8; 512], [u8; 256]) {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x = 1u16;
    let mut i = 0usize;
    while i < 255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11D;
        }
        i += 1;
    }
    exp[510] = exp[0];
    exp[511] = exp[1];
    (exp, log)
}

const GF_TABLES: ([u8; 512], [u8; 256]) = build_gf_tables();

#[inline]
fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let idx = usize::from(GF_TABLES.1[usize::from(a)]) + usize::from(GF_TABLES.1[usize::from(b)]);
    GF_TABLES.0[idx]
}

#[inline]
fn gf_inv(a: u8) -> u8 {
    debug_assert!(a != 0);
    GF_TABLES.0[255 - usize::from(GF_TABLES.1[usize::from(a)])]
}

/// Systematic Cauchy encoding row for parity index `i` and data index `j`.
/// Distinct `x_i = i` and `y_j = m + j` guarantee every k x k submatrix is invertible.
fn cauchy_entry(m: u8, i: usize, j: usize) -> u8 {
    let x = i as u8;
    let y = m + j as u8;
    gf_inv(x ^ y)
}

/// Return row `row` (in `0..k+m`) column `col` (in `0..k`) of `[I_k; C]`.
fn encode_coeff(k: usize, m: u8, row: usize, col: usize) -> u8 {
    if row < k {
        u8::from(row == col)
    } else {
        cauchy_entry(m, row - k, col)
    }
}

/// Invert a `k x k` matrix over GF(2^8) using Gauss-Jordan elimination.
fn invert_matrix(k: usize, mut mat: Vec<Vec<u8>>) -> Result<Vec<Vec<u8>>> {
    let mut inv = vec![vec![0u8; k]; k];
    for (i, row) in inv.iter_mut().enumerate() {
        row[i] = 1;
    }
    for col in 0..k {
        let Some(pivot) = (col..k).find(|&r| mat[r][col] != 0) else {
            return Err(Error::new(
                "parity_singular_matrix",
                "parity matrix could not be inverted",
            ));
        };
        if pivot != col {
            mat.swap(pivot, col);
            inv.swap(pivot, col);
        }
        let inv_diag = gf_inv(mat[col][col]);
        for c in 0..k {
            mat[col][c] = gf_mul(mat[col][c], inv_diag);
            inv[col][c] = gf_mul(inv[col][c], inv_diag);
        }
        for r in 0..k {
            if r == col || mat[r][col] == 0 {
                continue;
            }
            let factor = mat[r][col];
            for c in 0..k {
                mat[r][c] ^= gf_mul(factor, mat[col][c]);
                inv[r][c] ^= gf_mul(factor, inv[col][c]);
            }
        }
    }
    Ok(inv)
}

fn encode_stripe(data: &[Vec<u8>], k: usize, m: u8, shard_bytes: usize) -> Vec<Vec<u8>> {
    let mut parity = vec![vec![0u8; shard_bytes]; usize::from(m)];
    for (p, p_buf) in parity.iter_mut().enumerate() {
        for (d, d_buf) in data.iter().enumerate().take(k) {
            let coeff = cauchy_entry(m, p, d);
            for (dst, &src) in p_buf.iter_mut().zip(d_buf.iter()) {
                *dst ^= gf_mul(coeff, src);
            }
        }
    }
    parity
}

fn reconstruct_missing_shards(
    k: usize,
    m: u8,
    shard_bytes: usize,
    surviving: &[(usize, Vec<u8>)],
    missing_data: &[usize],
) -> Result<Vec<(usize, Vec<u8>)>> {
    let mut mat = Vec::with_capacity(k);
    for (row_idx, _) in surviving.iter().take(k) {
        let mut r = Vec::with_capacity(k);
        for col in 0..k {
            r.push(encode_coeff(k, m, *row_idx, col));
        }
        mat.push(r);
    }
    let inv = invert_matrix(k, mat)?;
    let mut recovered = Vec::with_capacity(missing_data.len());
    for &d in missing_data {
        let mut buf = vec![0u8; shard_bytes];
        for (s_idx, (_, s_buf)) in surviving.iter().take(k).enumerate() {
            let coeff = inv[d][s_idx];
            if coeff == 0 {
                continue;
            }
            for (dst, &src) in buf.iter_mut().zip(s_buf.iter()) {
                *dst ^= gf_mul(coeff, src);
            }
        }
        recovered.push((d, buf));
    }
    Ok(recovered)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ParityCreateReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub volume_label: String,
    pub sidecar_path: PathBuf,
    pub data_shards_per_stripe: u8,
    pub parity_shards_per_stripe: u8,
    pub shard_bytes: u32,
    pub stripes: u64,
    pub payload_bytes: u64,
    pub sidecar_bytes: u64,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ParityReport {
    pub schema_version: u32,
    pub ok: bool,
    pub status: &'static str,
    pub plan_id: String,
    pub volume_label: String,
    pub data_shards_per_stripe: u8,
    pub parity_shards_per_stripe: u8,
    pub shard_bytes: u32,
    pub stripes_checked: u64,
    pub damaged_shards: u64,
    pub recoverable_stripes: u64,
    pub unrecoverable_stripes: u64,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ParityRepairReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub volume_label: String,
    pub repaired_shards: u64,
    pub repaired_files: Vec<String>,
    pub verified_bytes: u64,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug)]
struct ParityHeader {
    plan_id: String,
    k: u8,
    m: u8,
    shard_bytes: usize,
    stripe_count: u64,
    total_payload_bytes: u64,
}

struct LogicalFile {
    path: String,
    full_path: PathBuf,
    start: u64,
    size: u64,
}

fn choose_params(total_bytes: u64, redundancy_percent: u8) -> (u8, u8, usize) {
    let k: u8 = if total_bytes <= 16 * 1024 {
        4
    } else if total_bytes <= 256 * 1024 {
        8
    } else {
        10
    };
    let m =
        ((u32::from(k) * u32::from(redundancy_percent)).div_ceil(100)).clamp(1, MAX_M as u32) as u8;
    let mut shard = MIN_SHARD_BYTES;
    while shard < DEFAULT_MAX_SHARD_BYTES
        && (shard as u64)
            .saturating_mul(u64::from(k))
            .saturating_mul(1024)
            < total_bytes
    {
        shard *= 2;
    }
    // Keep shard sizes identical for bundles <= 64 GiB; scale up to 4 MiB only when needed
    // so larger models stay within MAX_TOTAL_SHARDS.
    while shard < MAX_SHARD_BYTES
        && total_bytes
            .div_ceil((shard as u64).saturating_mul(u64::from(k)))
            .saturating_mul(u64::from(k))
            > MAX_TOTAL_SHARDS
    {
        shard *= 2;
    }
    (k, m, shard)
}

fn build_file_layout(bundle_dir: &Path, bundle: &seal::PublishedBundle) -> (Vec<LogicalFile>, u64) {
    let mut files: Vec<&seal::PublishedFile> = bundle.files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut layout = Vec::with_capacity(files.len());
    let mut offset = 0u64;
    for f in files {
        layout.push(LogicalFile {
            path: f.path.clone(),
            full_path: verify::local_path(bundle_dir, &f.path),
            start: offset,
            size: f.size_bytes,
        });
        offset = offset.saturating_add(f.size_bytes);
    }
    (layout, offset)
}

fn read_full_or_eof(reader: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut done = 0usize;
    while done < buf.len() {
        match reader.read(&mut buf[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

fn reject_symlink_or_non_file(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) || !meta.is_file() {
                return Err(Error::new(
                    "unsafe_vault_path",
                    "parity file path must not be a symlink, reparse point, or directory",
                ));
            }
            Ok(Some(meta))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(super::io(e)),
    }
}

fn read_logical_range(
    bundle_dir: &Path,
    layout: &[LogicalFile],
    offset: u64,
    buf: &mut [u8],
) -> Result<()> {
    buf.fill(0);
    let end = offset.saturating_add(buf.len() as u64);
    for file in layout {
        let f_end = file.start.saturating_add(file.size);
        if f_end <= offset || file.start >= end {
            continue;
        }
        let meta = verify::metadata_nofollow(bundle_dir, &file.path)?;
        if let Some(meta) = meta
            && !meta.is_file()
        {
            return Err(Error::new(
                "unsafe_vault_path",
                format!("{} is not a regular file", file.path),
            ));
        }
        let ov_start = offset.max(file.start);
        let ov_end = end.min(f_end);
        let file_off = ov_start - file.start;
        let dst_off = (ov_start - offset) as usize;
        let want = (ov_end - ov_start) as usize;
        let Ok(mut fh) = File::open(&file.full_path) else {
            // Missing file bytes remain zero and fail shard SHA-256 verification.
            continue;
        };
        if fh.seek(SeekFrom::Start(file_off)).is_err() {
            continue;
        }
        if read_full_or_eof(&mut fh, &mut buf[dst_off..dst_off + want]).is_err() {
            buf[dst_off..dst_off + want].fill(0);
        }
    }
    Ok(())
}

fn sidecar_expected_len(k: u8, m: u8, shard_bytes: usize, stripe_count: u64) -> Option<u64> {
    let hash_bytes = stripe_count
        .checked_mul(u64::from(k))?
        .checked_mul(DIGEST_LEN as u64)?;
    let parity_bytes = stripe_count
        .checked_mul(u64::from(m))?
        .checked_mul(shard_bytes as u64)?;
    (HEADER_LEN as u64)
        .checked_add(hash_bytes)?
        .checked_add(parity_bytes)?
        .checked_add(DIGEST_LEN as u64)
}

fn encode_header(header: &ParityHeader) -> [u8; HEADER_LEN] {
    let mut out = [0u8; HEADER_LEN];
    out[0..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&VERSION.to_le_bytes());
    out[12..76].copy_from_slice(header.plan_id.as_bytes());
    out[76] = header.k;
    out[77] = header.m;
    out[78..82].copy_from_slice(&(header.shard_bytes as u32).to_le_bytes());
    out[82..90].copy_from_slice(&header.stripe_count.to_le_bytes());
    out[90..98].copy_from_slice(&header.total_payload_bytes.to_le_bytes());
    out
}

fn decode_header(bytes: &[u8]) -> Result<ParityHeader> {
    if bytes.len() < HEADER_LEN || &bytes[0..8] != MAGIC {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar header is invalid",
        ));
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    let plan_id = std::str::from_utf8(&bytes[12..76])
        .map_err(|_| Error::new("parity_corrupted", "parity plan id is not valid UTF-8"))?
        .to_owned();
    let k = bytes[76];
    let m = bytes[77];
    let shard_bytes = u32::from_le_bytes(bytes[78..82].try_into().expect("4 bytes")) as usize;
    let stripe_count = u64::from_le_bytes(bytes[82..90].try_into().expect("8 bytes"));
    let total_payload_bytes = u64::from_le_bytes(bytes[90..98].try_into().expect("8 bytes"));
    if version != VERSION
        || k == 0
        || usize::from(k) > MAX_K
        || m == 0
        || usize::from(m) > MAX_M
        || !(MIN_SHARD_BYTES..=MAX_SHARD_BYTES).contains(&shard_bytes)
        || stripe_count == 0
        || stripe_count.saturating_mul(u64::from(k)) > MAX_TOTAL_SHARDS
    {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar parameters are unsupported or corrupted",
        ));
    }
    Ok(ParityHeader {
        plan_id,
        k,
        m,
        shard_bytes,
        stripe_count,
        total_payload_bytes,
    })
}

fn load_and_verify_sidecar(
    sidecar_path: &Path,
    expected_plan_id: &str,
    expected_payload_bytes: u64,
) -> Result<(ParityHeader, File)> {
    check_path(sidecar_path)?;
    let meta = fs::symlink_metadata(sidecar_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::new("parity_missing", "no parity sidecar found for this plan")
        } else {
            super::io(e)
        }
    })?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() < (HEADER_LEN + DIGEST_LEN) as u64
    {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar is not a valid regular file",
        ));
    }
    let mut file = File::open(sidecar_path).map_err(super::io)?;
    let mut header_buf = [0u8; HEADER_LEN];
    file.read_exact(&mut header_buf).map_err(super::io)?;
    let header = decode_header(&header_buf)?;
    let expected_len =
        sidecar_expected_len(header.k, header.m, header.shard_bytes, header.stripe_count)
            .ok_or_else(|| Error::new("parity_corrupted", "parity sidecar size overflows"))?;
    if meta.len() != expected_len {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar length does not match header",
        ));
    }
    if header.plan_id != expected_plan_id || header.total_payload_bytes != expected_payload_bytes {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar does not match this custody bundle",
        ));
    }
    let stripe_span = (header.shard_bytes as u64)
        .checked_mul(u64::from(header.k))
        .ok_or_else(|| Error::new("parity_corrupted", "parity stripe span overflows"))?;
    if expected_payload_bytes == 0
        || header.stripe_count != expected_payload_bytes.div_ceil(stripe_span)
    {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar stripe count does not match bundle payload size",
        ));
    }
    // Verify trailing SHA-256 over all bytes preceding the final 32-byte trailer.
    file.rewind().map_err(super::io)?;
    let mut hasher = Sha256::new();
    let mut remaining = expected_len - DIGEST_LEN as u64;
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want]).map_err(super::io)?;
        if n == 0 {
            return Err(Error::new(
                "parity_corrupted",
                "parity sidecar ended unexpectedly",
            ));
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    let mut trailer = [0u8; DIGEST_LEN];
    file.read_exact(&mut trailer).map_err(super::io)?;
    if hasher.finalize().as_slice() != trailer {
        return Err(Error::new(
            "parity_corrupted",
            "parity sidecar checksum mismatch",
        ));
    }
    Ok((header, file))
}

fn custody_bundle_location(
    config: &Config,
    plan_id: &str,
    require_writable: bool,
) -> Result<(
    super::Catalog,
    String,
    String,
    String,
    PathBuf,
    seal::PublishedBundle,
)> {
    let catalog = open_catalog(config, false)?;
    let owner = identities(&catalog, config)?;
    let status = report(&catalog, config)?;
    let (volume_label, repo_id, revision, relative_dir, provenance, manifest): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = catalog
        .db
        .query_row(
            "SELECT volume_label, repo_id, resolved_revision, relative_dir, provenance, manifest FROM custody WHERE plan_id = ?1",
            [plan_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(db)?
        .ok_or_else(|| Error::new("plan_not_found", "no custody record found for this plan"))?;
    let vol = status
        .volumes
        .iter()
        .find(|v| v.label == volume_label && v.state == "mounted")
        .ok_or_else(|| Error::new("volume_unavailable", "custody volume is not mounted"))?;
    if require_writable && vol.read_only {
        return Err(Error::new(
            "volume_unavailable",
            "custody volume must be writable",
        ));
    }
    vol.require_identity(&owner.vault_id)?;
    let bundle_dir = validated_bundle_dir(&vol.path, &repo_id, &revision, &relative_dir)?;
    let bundle = seal::read_published_bundle(&bundle_dir.join(seal::BUNDLE_NAME))?;
    if bundle.bundle_id != plan_id
        || !bundle.repo_id.eq_ignore_ascii_case(&repo_id)
        || bundle.resolved_revision != revision
    {
        return Err(Error::new(
            "bundle_identity_mismatch",
            "bundle identity does not match catalog record",
        ));
    }
    Ok((
        catalog,
        volume_label,
        provenance,
        manifest,
        bundle_dir,
        bundle,
    ))
}

/// Generate a Reed-Solomon parity sidecar for one verified custody copy.
pub fn parity_create(
    config: &Config,
    plan_id: &str,
    redundancy_percent: u8,
) -> Result<ParityCreateReport> {
    if !(5..=50).contains(&redundancy_percent) {
        return Err(Error::new(
            "invalid_arguments",
            "redundancy percent must be between 5 and 50",
        ));
    }
    let (_catalog, volume_label, provenance, manifest, bundle_dir, bundle) =
        custody_bundle_location(config, plan_id, true)?;
    verify_copy_dir_with_manifest(
        &bundle_dir,
        plan_id,
        &bundle.repo_id,
        &bundle.resolved_revision,
        "custody",
        &provenance,
        Some(&manifest),
        true,
    )?;
    let (layout, total_payload_bytes) = build_file_layout(&bundle_dir, &bundle);
    if total_payload_bytes == 0 {
        return Err(Error::new(
            "empty_bundle",
            "cannot generate parity for an empty payload",
        ));
    }
    let (k, m, shard_bytes) = choose_params(total_payload_bytes, redundancy_percent);
    let stripe_span = (shard_bytes as u64).saturating_mul(u64::from(k));
    let stripe_count = total_payload_bytes.div_ceil(stripe_span);
    if !stripe_count
        .checked_mul(u64::from(k))
        .is_some_and(|total_shards| total_shards <= MAX_TOTAL_SHARDS)
    {
        return Err(Error::new(
            "invalid_arguments",
            "bundle exceeds maximum supported parity payload size",
        ));
    }
    let header = ParityHeader {
        plan_id: plan_id.to_owned(),
        k,
        m,
        shard_bytes,
        stripe_count,
        total_payload_bytes,
    };
    let header_bytes = encode_header(&header);
    let tmp_path = bundle_dir.join(PARITY_TMP);
    let final_path = bundle_dir.join(PARITY_SIDECAR);
    check_path(&tmp_path)?;
    check_path(&final_path)?;
    reject_symlink_or_non_file(&final_path)?;
    if reject_symlink_or_non_file(&tmp_path)?.is_some() {
        fs::remove_file(&tmp_path).map_err(super::io)?;
    }

    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(super::io)?;
    out.write_all(&header_bytes).map_err(super::io)?;

    let k_usize = usize::from(k);
    let m_usize = usize::from(m);
    let digest_section_len = stripe_count
        .saturating_mul(u64::from(k))
        .saturating_mul(DIGEST_LEN as u64);
    let parity_section_start = (HEADER_LEN as u64).saturating_add(digest_section_len);
    let mut digest_buf = vec![0u8; digest_section_len as usize];
    // Write placeholder for digests, then stream parity bytes sequentially.
    out.write_all(&digest_buf).map_err(super::io)?;
    out.seek(SeekFrom::Start(parity_section_start))
        .map_err(super::io)?;

    let mut data_shards = vec![vec![0u8; shard_bytes]; k_usize];
    for stripe in 0..stripe_count {
        for (s, shard) in data_shards.iter_mut().enumerate() {
            let offset = stripe.saturating_mul(stripe_span) + (s as u64) * (shard_bytes as u64);
            read_logical_range(&bundle_dir, &layout, offset, shard)?;
            let digest = Sha256::digest(shard.as_slice());
            let pos = (stripe as usize * k_usize + s) * DIGEST_LEN;
            digest_buf[pos..pos + DIGEST_LEN].copy_from_slice(&digest);
        }
        let parity = encode_stripe(&data_shards, k_usize, m, shard_bytes);
        for p_shard in parity.iter().take(m_usize) {
            out.write_all(p_shard).map_err(super::io)?;
        }
    }
    // Backfill the real digest table, compute whole-file trailer hash, and sync.
    out.seek(SeekFrom::Start(HEADER_LEN as u64))
        .map_err(super::io)?;
    out.write_all(&digest_buf).map_err(super::io)?;
    out.flush().map_err(super::io)?;
    drop(out);

    // Recompute trailing SHA-256 cleanly from start through end of parity bytes.
    let mut verify_fh = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&tmp_path)
        .map_err(super::io)?;
    verify_fh.rewind().map_err(super::io)?;
    let mut full_hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = verify_fh.read(&mut buf).map_err(super::io)?;
        if n == 0 {
            break;
        }
        full_hasher.update(&buf[..n]);
    }
    let trailer = full_hasher.finalize();
    verify_fh.write_all(&trailer).map_err(super::io)?;
    verify_fh.sync_all().map_err(super::io)?;
    let sidecar_bytes = verify_fh.metadata().map_err(super::io)?.len();
    drop(verify_fh);

    fs::rename(&tmp_path, &final_path).map_err(super::io)?;
    adoption::sync_dir(&bundle_dir)?;

    Ok(ParityCreateReport {
        schema_version: 1,
        status: "created",
        plan_id: plan_id.to_owned(),
        volume_label,
        sidecar_path: final_path,
        data_shards_per_stripe: k,
        parity_shards_per_stripe: m,
        shard_bytes: shard_bytes as u32,
        stripes: stripe_count,
        payload_bytes: total_payload_bytes,
        sidecar_bytes,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Verify a custody copy against its Reed-Solomon parity sidecar without mutating disk.
pub fn parity_verify(config: &Config, plan_id: &str) -> Result<ParityReport> {
    let (_catalog, volume_label, _provenance, _manifest, bundle_dir, bundle) =
        custody_bundle_location(config, plan_id, false)?;
    let (layout, total_payload_bytes) = build_file_layout(&bundle_dir, &bundle);
    let sidecar_path = bundle_dir.join(PARITY_SIDECAR);
    let (header, mut sidecar) =
        load_and_verify_sidecar(&sidecar_path, plan_id, total_payload_bytes)?;
    let k = usize::from(header.k);
    let m = usize::from(header.m);
    let stripe_span = (header.shard_bytes as u64).saturating_mul(k as u64);
    sidecar
        .seek(SeekFrom::Start(HEADER_LEN as u64))
        .map_err(super::io)?;

    let mut damaged_shards = 0u64;
    let mut recoverable_stripes = 0u64;
    let mut unrecoverable_stripes = 0u64;
    let mut shard_buf = vec![0u8; header.shard_bytes];
    let mut expected_digest = [0u8; DIGEST_LEN];

    for stripe in 0..header.stripe_count {
        let mut stripe_damaged = 0usize;
        for s in 0..k {
            sidecar
                .read_exact(&mut expected_digest)
                .map_err(super::io)?;
            let offset =
                stripe.saturating_mul(stripe_span) + (s as u64) * (header.shard_bytes as u64);
            read_logical_range(&bundle_dir, &layout, offset, &mut shard_buf)?;
            if Sha256::digest(&shard_buf).as_slice() != expected_digest {
                stripe_damaged += 1;
                damaged_shards += 1;
            }
        }
        if stripe_damaged > m {
            unrecoverable_stripes += 1;
        } else if stripe_damaged > 0 {
            recoverable_stripes += 1;
        }
    }
    let (ok, status) = if unrecoverable_stripes > 0 {
        (false, "unrecoverable")
    } else if damaged_shards > 0 {
        (false, "recoverable")
    } else {
        (true, "healthy")
    };
    Ok(ParityReport {
        schema_version: 1,
        ok,
        status,
        plan_id: plan_id.to_owned(),
        volume_label,
        data_shards_per_stripe: header.k,
        parity_shards_per_stripe: header.m,
        shard_bytes: header.shard_bytes as u32,
        stripes_checked: header.stripe_count,
        damaged_shards,
        recoverable_stripes,
        unrecoverable_stripes,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

/// Reconstruct damaged data shards from `.modelprepper-parity.bin` and verify
/// the repaired bundle against `modelprepper-bundle.json` SHA-256 and SHA-512.
pub fn parity_repair(config: &Config, plan_id: &str) -> Result<ParityRepairReport> {
    let now = unix_now()?;
    let (catalog, volume_label, provenance, manifest, bundle_dir, bundle) =
        custody_bundle_location(config, plan_id, true)?;
    let (layout, total_payload_bytes) = build_file_layout(&bundle_dir, &bundle);
    let sidecar_path = bundle_dir.join(PARITY_SIDECAR);
    let (header, mut sidecar) =
        load_and_verify_sidecar(&sidecar_path, plan_id, total_payload_bytes)?;
    let k = usize::from(header.k);
    let m = usize::from(header.m);
    let shard_bytes = header.shard_bytes;
    let stripe_span = (shard_bytes as u64).saturating_mul(k as u64);
    let parity_section_start = (HEADER_LEN as u64)
        + header
            .stripe_count
            .saturating_mul(k as u64)
            .saturating_mul(DIGEST_LEN as u64);

    // Phase 1: check every stripe before mutating any file.
    let mut repairs: Vec<(u64, u64, Vec<u8>)> = Vec::new();
    let mut repaired_shards = 0u64;
    for stripe in 0..header.stripe_count {
        sidecar
            .seek(SeekFrom::Start(
                (HEADER_LEN as u64) + stripe * (k as u64) * (DIGEST_LEN as u64),
            ))
            .map_err(super::io)?;
        let mut surviving_data = Vec::with_capacity(k);
        let mut missing_data = Vec::new();
        for s in 0..k {
            let mut expected_digest = [0u8; DIGEST_LEN];
            sidecar
                .read_exact(&mut expected_digest)
                .map_err(super::io)?;
            let offset = stripe.saturating_mul(stripe_span) + (s as u64) * (shard_bytes as u64);
            let mut buf = vec![0u8; shard_bytes];
            read_logical_range(&bundle_dir, &layout, offset, &mut buf)?;
            if Sha256::digest(&buf).as_slice() == expected_digest {
                surviving_data.push((s, buf));
            } else {
                missing_data.push(s);
            }
        }
        if missing_data.is_empty() {
            continue;
        }
        if missing_data.len() > m {
            return Err(Error::new(
                "parity_unrecoverable",
                format!(
                    "stripe {stripe} has {} damaged shards, exceeding parity capacity {m}",
                    missing_data.len()
                ),
            ));
        }
        let mut surviving = surviving_data;
        let parity_offset = parity_section_start + stripe * (m as u64) * (shard_bytes as u64);
        sidecar
            .seek(SeekFrom::Start(parity_offset))
            .map_err(super::io)?;
        for p in 0..m {
            if surviving.len() >= k {
                break;
            }
            let mut p_buf = vec![0u8; shard_bytes];
            sidecar.read_exact(&mut p_buf).map_err(super::io)?;
            surviving.push((k + p, p_buf));
        }
        let recovered =
            reconstruct_missing_shards(k, header.m, shard_bytes, &surviving, &missing_data)?;
        for (s, buf) in recovered {
            let offset = stripe.saturating_mul(stripe_span) + (s as u64) * (shard_bytes as u64);
            repairs.push((offset, offset + shard_bytes as u64, buf));
            repaired_shards += 1;
        }
    }
    repairs.sort_by_key(|(rs, _, _)| *rs);

    // Phase 2: stream reconstruction of only affected files, verifying SHA-256 and
    // recorded SHA-512 before renaming over the live custody file.
    let mut repaired_files = Vec::new();
    let mut chunk_buf = vec![0u8; 64 * 1024];
    for file in &layout {
        let f_end = file.start.saturating_add(file.size);
        let file_repairs: Vec<(u64, u64, &[u8])> = repairs
            .iter()
            .filter_map(|(rs, re, buf)| {
                if *rs >= f_end || *re <= file.start {
                    return None;
                }
                let ov_start = (*rs).max(file.start);
                let ov_end = (*re).min(f_end);
                let src_off = (ov_start - *rs) as usize;
                let len = (ov_end - ov_start) as usize;
                Some((
                    ov_start - file.start,
                    ov_end - file.start,
                    &buf[src_off..src_off + len],
                ))
            })
            .collect();
        if file_repairs.is_empty() {
            continue;
        }
        let expected_file = bundle
            .files
            .iter()
            .find(|f| f.path == file.path)
            .ok_or_else(|| {
                Error::new("parity_unrecoverable", "repaired file missing from bundle")
            })?;
        let existing_meta = verify::metadata_nofollow(&bundle_dir, &file.path)?;
        if let Some(meta) = &existing_meta
            && !meta.is_file()
        {
            return Err(Error::new(
                "unsafe_vault_path",
                format!("{} is not a regular file", file.path),
            ));
        }
        if let Some(parent) = file.full_path.parent() {
            super::create_dir_all_synced(&bundle_dir, parent)?;
        }
        let partial = adoption::partial_path(&file.full_path);
        check_path(&partial)?;
        reject_symlink_or_non_file(&file.full_path)?;
        if reject_symlink_or_non_file(&partial)?.is_some() {
            fs::remove_file(&partial).map_err(super::io)?;
        }
        let mut existing = if existing_meta.is_some() {
            Some(File::open(&file.full_path).map_err(super::io)?)
        } else {
            None
        };
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
            .map_err(super::io)?;

        let write_result: Result<(String, String)> = (|| {
            let mut h256 = Sha256::new();
            let mut h512 = Sha512::new();
            let mut pos = 0u64;
            let mut r_idx = 0usize;
            while pos < file.size {
                let want = (file.size - pos).min(chunk_buf.len() as u64) as usize;
                let chunk = &mut chunk_buf[..want];
                if let Some(fh) = existing.as_mut() {
                    let read_n = read_full_or_eof(fh, chunk).map_err(super::io)?;
                    if read_n < want {
                        chunk[read_n..].fill(0);
                    }
                } else {
                    chunk.fill(0);
                }
                let chunk_end = pos + want as u64;
                while r_idx < file_repairs.len() && file_repairs[r_idx].1 <= pos {
                    r_idx += 1;
                }
                let mut scan = r_idx;
                while scan < file_repairs.len() && file_repairs[scan].0 < chunk_end {
                    let (rs, re, bytes) = file_repairs[scan];
                    let ov_start = rs.max(pos);
                    let ov_end = re.min(chunk_end);
                    let dst_off = (ov_start - pos) as usize;
                    let src_off = (ov_start - rs) as usize;
                    let len = (ov_end - ov_start) as usize;
                    chunk[dst_off..dst_off + len].copy_from_slice(&bytes[src_off..src_off + len]);
                    scan += 1;
                }
                out.write_all(chunk).map_err(super::io)?;
                h256.update(&*chunk);
                h512.update(&*chunk);
                pos = chunk_end;
            }
            out.flush().map_err(super::io)?;
            out.sync_all().map_err(super::io)?;
            Ok((hex(&h256.finalize()), hex(&h512.finalize())))
        })();
        drop(out);
        drop(existing);
        let (actual_256, actual_512) = match write_result {
            Ok(digests) => digests,
            Err(err) => {
                let _ = fs::remove_file(&partial);
                return Err(err);
            }
        };
        if actual_256 != expected_file.sha256
            || expected_file
                .sha512
                .as_deref()
                .is_some_and(|exp| actual_512 != exp)
        {
            let _ = fs::remove_file(&partial);
            return Err(Error::new(
                "parity_unrecoverable",
                format!(
                    "reconstructed {} failed manifest hash verification; original file left untouched",
                    file.path
                ),
            ));
        }
        fs::rename(&partial, &file.full_path).map_err(super::io)?;
        if let Some(parent) = file.full_path.parent() {
            adoption::sync_dir(parent)?;
        }
        repaired_files.push(file.path.clone());
    }

    let verified_bytes = verify_copy_dir_with_manifest(
        &bundle_dir,
        plan_id,
        &bundle.repo_id,
        &bundle.resolved_revision,
        "custody",
        &provenance,
        Some(&manifest),
        true,
    )?;
    record_verification(
        &catalog,
        "custody",
        plan_id,
        &volume_label,
        "verified",
        "repaired from Reed-Solomon parity sidecar and verified",
        now,
    )?;

    Ok(ParityRepairReport {
        schema_version: 1,
        status: if repaired_shards == 0 {
            "already_healthy"
        } else {
            "repaired"
        },
        plan_id: plan_id.to_owned(),
        volume_label,
        repaired_shards,
        repaired_files,
        verified_bytes,
        network_contact: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gf256_arithmetic_and_cauchy_matrix_invert() {
        for a in 1u8..=255 {
            let inv = gf_inv(a);
            assert_eq!(gf_mul(a, inv), 1, "inverse failed for {a}");
        }
        assert_eq!(gf_mul(0, 42), 0);
        assert_eq!(gf_mul(42, 0), 0);
        let data: Vec<Vec<u8>> = (0..4)
            .map(|i| (0..16).map(|j| (i * 37 + j * 13 + 5) as u8).collect())
            .collect();
        let parity = encode_stripe(&data, 4, 2, 16);
        // Drop data shards 1 and 3, rebuild from data 0,2 and parity 0,1.
        let surviving = vec![
            (0, data[0].clone()),
            (2, data[2].clone()),
            (4, parity[0].clone()),
            (5, parity[1].clone()),
        ];
        let recovered = reconstruct_missing_shards(4, 2, 16, &surviving, &[1, 3]).unwrap();
        assert_eq!(recovered[0], (1, data[1].clone()));
        assert_eq!(recovered[1], (3, data[3].clone()));
    }

    #[test]
    fn parity_create_verify_repair_and_error_guards() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let primary = root.join("primary");
        let mut config = Config::default_for(root.join("catalog"), primary.clone());
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();

        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        let payload_a: Vec<u8> = (0..900).map(|i| ((i * 29 + 7) % 256) as u8).collect();
        let payload_b: Vec<u8> = (0..600).map(|i| ((i * 17 + 3) % 256) as u8).collect();
        fs::write(src.join("a.bin"), &payload_a).unwrap();
        fs::write(src.join("b.bin"), &payload_b).unwrap();

        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/parity-model",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        // Redundancy bounds and missing sidecar checks.
        assert_eq!(
            parity_create(&config, &imported.plan_id, 4)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(
            parity_create(&config, &imported.plan_id, 51)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(
            parity_verify(&config, &imported.plan_id).unwrap_err().code,
            "parity_missing"
        );

        // Create with 50% redundancy -> k=4, m=2 (can recover 2 damaged shards per stripe).
        let created = parity_create(&config, &imported.plan_id, 50).unwrap();
        assert_eq!(created.status, "created");
        assert_eq!(created.data_shards_per_stripe, 4);
        assert_eq!(created.parity_shards_per_stripe, 2);
        assert!(created.sidecar_path.is_file());
        let create_text = crate::present::render_parity_create(&created, 80);
        assert!(create_text.contains("created"));

        let healthy = parity_verify(&config, &imported.plan_id).unwrap();
        assert!(healthy.ok);
        assert_eq!(healthy.status, "healthy");
        assert!(!healthy.vault_mutated);
        let healthy_text = crate::present::render_parity_report(&healthy, 80);
        assert!(healthy_text.contains("healthy"));

        // Corrupt 2 distinct shards (in stripe 0, offsets 0..256 and 256..512 of a.bin).
        let a_path = imported.path.join("a.bin");
        let b_path = imported.path.join("b.bin");
        let mut corrupted = payload_a.clone();
        corrupted[10] ^= 0xFF;
        corrupted[300] ^= 0xAA;
        fs::write(&a_path, &corrupted).unwrap();
        // Leave a stale .partial beside a.bin to verify cleanup before atomic rewrite.
        fs::write(adoption::partial_path(&a_path), b"stale").unwrap();

        let dmg = parity_verify(&config, &imported.plan_id).unwrap();
        assert!(!dmg.ok);
        assert_eq!(dmg.status, "recoverable");
        assert_eq!(dmg.damaged_shards, 2);
        assert_eq!(dmg.recoverable_stripes, 1);

        let repaired = parity_repair(&config, &imported.plan_id).unwrap();
        assert_eq!(repaired.status, "repaired");
        assert_eq!(repaired.repaired_shards, 2);
        assert_eq!(repaired.repaired_files, vec!["a.bin"]);
        assert_eq!(fs::read(&a_path).unwrap(), payload_a);
        assert_eq!(fs::read(&b_path).unwrap(), payload_b);
        let repair_text = crate::present::render_parity_repair(&repaired, 80);
        assert!(repair_text.contains("repaired"));

        // Corrupt a byte inside the second file (b.bin, stripe 1) and verify repair leaves a.bin untouched.
        let mut bad_b = payload_b.clone();
        bad_b[400] ^= 0x33;
        fs::write(&b_path, &bad_b).unwrap();
        let rep_b = parity_repair(&config, &imported.plan_id).unwrap();
        assert_eq!(rep_b.status, "repaired");
        assert_eq!(rep_b.repaired_files, vec!["b.bin"]);
        assert_eq!(fs::read(&b_path).unwrap(), payload_b);

        // Recreating parity removes any leftover PARITY_TMP cleanly.
        let stale_tmp = imported.path.join(PARITY_TMP);
        fs::write(&stale_tmp, b"leftover").unwrap();
        let recreated = parity_create(&config, &imported.plan_id, 50).unwrap();
        assert_eq!(recreated.status, "created");
        assert!(!stale_tmp.exists());

        // Second repair is a no-op.
        let noop = parity_repair(&config, &imported.plan_id).unwrap();
        assert_eq!(noop.status, "already_healthy");
        assert_eq!(noop.repaired_shards, 0);

        // Full verify_sealed remains green and ignores parity sidecar.
        let sealed = crate::vault::verify_sealed(&config, &imported.plan_id).unwrap();
        assert!(sealed.matched);

        // Corrupt 3 distinct shards in stripe 0 (> m=2) -> unrecoverable, refuses write.
        let mut too_bad = payload_a.clone();
        too_bad[5] ^= 0x55;
        too_bad[260] ^= 0x55;
        too_bad[520] ^= 0x55;
        fs::write(&a_path, &too_bad).unwrap();
        let unrec = parity_verify(&config, &imported.plan_id).unwrap();
        assert!(!unrec.ok);
        assert_eq!(unrec.status, "unrecoverable");
        assert_eq!(unrec.unrecoverable_stripes, 1);
        assert_eq!(
            parity_repair(&config, &imported.plan_id).unwrap_err().code,
            "parity_unrecoverable"
        );
        // Tampered file was not modified when repair refused.
        assert_eq!(fs::read(&a_path).unwrap(), too_bad);

        // Tampered sidecar fails closed.
        let mut sidecar_bytes = fs::read(&created.sidecar_path).unwrap();
        sidecar_bytes[HEADER_LEN + 2] ^= 0x01;
        fs::write(&created.sidecar_path, &sidecar_bytes).unwrap();
        assert_eq!(
            parity_verify(&config, &imported.plan_id).unwrap_err().code,
            "parity_corrupted"
        );
        // Invalid header magic fails closed.
        assert_eq!(decode_header(b"BAD").unwrap_err().code, "parity_corrupted");
        // Missing plan fails cleanly.
        assert_eq!(
            parity_verify(&config, &"0".repeat(64)).unwrap_err().code,
            "plan_not_found"
        );
    }

    #[test]
    fn choose_params_and_sidecar_validation_cover_edge_branches() {
        assert_eq!(choose_params(1024, 10).0, 4);
        assert_eq!(choose_params(64 * 1024, 25).0, 8);
        assert_eq!(choose_params(2 * 1024 * 1024, 20), (10, 2, 256));
        assert_eq!(choose_params(512 * 1024 * 1024, 10).2, 65_536);

        // Invert singular matrix returns parity_singular_matrix.
        let singular = vec![vec![1, 2], vec![1, 2]];
        assert_eq!(
            invert_matrix(2, singular).unwrap_err().code,
            "parity_singular_matrix"
        );

        // Bad header parameter combinations fail closed.
        let good = ParityHeader {
            plan_id: "a".repeat(64),
            k: 4,
            m: 2,
            shard_bytes: 256,
            stripe_count: 1,
            total_payload_bytes: 512,
        };
        assert_eq!(decode_header(&encode_header(&good)).unwrap().k, 4);
        let mut bad_ver = encode_header(&good);
        bad_ver[8] = 9;
        assert_eq!(
            decode_header(&bad_ver).unwrap_err().code,
            "parity_corrupted"
        );
        let mut bad_k = encode_header(&good);
        bad_k[76] = 0;
        assert_eq!(decode_header(&bad_k).unwrap_err().code, "parity_corrupted");
        let mut bad_m = encode_header(&good);
        bad_m[77] = 9;
        assert_eq!(decode_header(&bad_m).unwrap_err().code, "parity_corrupted");
        let mut bad_utf8 = encode_header(&good);
        bad_utf8[12] = 0xFF;
        assert_eq!(
            decode_header(&bad_utf8).unwrap_err().code,
            "parity_corrupted"
        );

        // Sidecar length mismatch, wrong plan_id, wrong payload bytes, and short file.
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let sc = root.join("sc.bin");
        fs::write(&sc, b"tiny").unwrap();
        assert_eq!(
            load_and_verify_sidecar(&sc, &"a".repeat(64), 512)
                .unwrap_err()
                .code,
            "parity_corrupted"
        );
        let expected_len = sidecar_expected_len(4, 2, 256, 1).unwrap() as usize;
        let mut full = vec![0u8; expected_len];
        full[..HEADER_LEN].copy_from_slice(&encode_header(&good));
        let digest = Sha256::digest(&full[..expected_len - DIGEST_LEN]);
        full[expected_len - DIGEST_LEN..].copy_from_slice(&digest);
        fs::write(&sc, &full).unwrap();
        // Wrong plan id fails.
        assert_eq!(
            load_and_verify_sidecar(&sc, &"b".repeat(64), 512)
                .unwrap_err()
                .code,
            "parity_corrupted"
        );
        // Wrong payload size fails.
        assert_eq!(
            load_and_verify_sidecar(&sc, &"a".repeat(64), 999)
                .unwrap_err()
                .code,
            "parity_corrupted"
        );
        // Truncated length fails.
        fs::write(&sc, &full[..expected_len - 1]).unwrap();
        assert_eq!(
            load_and_verify_sidecar(&sc, &"a".repeat(64), 512)
                .unwrap_err()
                .code,
            "parity_corrupted"
        );
        // Exact match succeeds.
        fs::write(&sc, &full).unwrap();
        assert!(load_and_verify_sidecar(&sc, &"a".repeat(64), 512).is_ok());

        // Missing file inside read_logical_range leaves zeros without panicking.
        let layout = vec![LogicalFile {
            path: "missing.bin".into(),
            full_path: root.join("missing.bin"),
            start: 0,
            size: 100,
        }];
        let mut buf = vec![1u8; 64];
        read_logical_range(&root, &layout, 0, &mut buf).unwrap();
        assert!(buf.iter().all(|&b| b == 0));

        // Swap matrix is its own inverse and exercises the pivot-swap branch.
        let swap_mat = vec![vec![0u8, 1u8], vec![1u8, 0u8]];
        let inv = invert_matrix(2, swap_mat.clone()).unwrap();
        assert_eq!(inv, swap_mat);

        // Bundles > 64 GiB scale shard size above 65_536 while staying within MAX_TOTAL_SHARDS.
        let (big_k, _big_m, big_shard) = choose_params(100 * 1024 * 1024 * 1024, 10);
        assert!(big_shard > DEFAULT_MAX_SHARD_BYTES);
        assert!(
            (100_u64 * 1024 * 1024 * 1024).div_ceil((big_shard as u64) * u64::from(big_k))
                * u64::from(big_k)
                <= MAX_TOTAL_SHARDS
        );

        // Tampered stripe_count (valid trailer, valid total_payload_bytes) is rejected.
        let bad_stripes = ParityHeader {
            plan_id: "a".repeat(64),
            k: 4,
            m: 2,
            shard_bytes: 256,
            stripe_count: 1,
            total_payload_bytes: 4096,
        };
        let bad_len = sidecar_expected_len(4, 2, 256, 1).unwrap() as usize;
        let mut bad_sc = vec![0u8; bad_len];
        bad_sc[..HEADER_LEN].copy_from_slice(&encode_header(&bad_stripes));
        let bad_digest = Sha256::digest(&bad_sc[..bad_len - DIGEST_LEN]);
        bad_sc[bad_len - DIGEST_LEN..].copy_from_slice(&bad_digest);
        let bad_sc_path = root.join("bad-stripes.bin");
        fs::write(&bad_sc_path, &bad_sc).unwrap();
        assert_eq!(
            load_and_verify_sidecar(&bad_sc_path, &"a".repeat(64), 4096)
                .unwrap_err()
                .code,
            "parity_corrupted"
        );
    }

    #[test]
    fn parity_repair_streams_multichunk_and_rejects_symlinks_and_bad_relative_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let primary = root.join("primary");
        let mut config = Config::default_for(root.join("catalog"), primary.clone());
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();

        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        let large_payload: Vec<u8> = (0..(200 * 1024)).map(|i| (i * 37 % 251) as u8).collect();
        fs::write(src.join("big.bin"), &large_payload).unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/big",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        parity_create(&config, &imported.plan_id, 20).unwrap();

        let big_path = imported.path.join("big.bin");
        let mut damaged = large_payload.clone();
        damaged[100_000] ^= 0xFF;
        fs::write(&big_path, &damaged).unwrap();
        let repaired = parity_repair(&config, &imported.plan_id).unwrap();
        assert_eq!(repaired.status, "repaired");
        assert_eq!(fs::read(&big_path).unwrap(), large_payload);

        #[cfg(unix)]
        {
            let target = root.join("outside.bin");
            fs::write(&target, &large_payload).unwrap();
            fs::remove_file(&big_path).unwrap();
            std::os::unix::fs::symlink(&target, &big_path).unwrap();
            assert_eq!(
                parity_verify(&config, &imported.plan_id).unwrap_err().code,
                "unsafe_path"
            );
            assert_eq!(
                parity_repair(&config, &imported.plan_id).unwrap_err().code,
                "unsafe_path"
            );
        }

        let catalog = open_catalog(&config, false).unwrap();
        catalog
            .db
            .execute(
                "UPDATE custody SET relative_dir = '../../outside' WHERE plan_id = ?1",
                [&imported.plan_id],
            )
            .unwrap();
        drop(catalog);
        assert_eq!(
            parity_verify(&config, &imported.plan_id).unwrap_err().code,
            "unsafe_vault_path"
        );

        // reject_symlink_or_non_file rejects directories and parity_create refuses dir at tmp/sidecar.
        let dir_target = root.join("not-a-file");
        fs::create_dir_all(&dir_target).unwrap();
        assert_eq!(
            reject_symlink_or_non_file(&dir_target).unwrap_err().code,
            "unsafe_vault_path"
        );
        let dir2 = tempfile::tempdir().unwrap();
        let root2 = fs::canonicalize(dir2.path()).unwrap();
        let mut cfg2 = Config::default_for(root2.join("catalog"), root2.join("primary"));
        cfg2.storage.min_free_bytes = 1024;
        crate::vault::initialize(&cfg2).unwrap();
        let src2 = root2.join("src");
        fs::create_dir_all(&src2).unwrap();
        fs::write(src2.join("a.bin"), vec![7u8; 4096]).unwrap();
        let imp2 = crate::vault::import_baseline(
            &cfg2,
            &src2,
            "example/p2",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        fs::create_dir_all(imp2.path.join(PARITY_TMP)).unwrap();
        assert_eq!(
            parity_create(&cfg2, &imp2.plan_id, 20).unwrap_err().code,
            "unsafe_vault_path"
        );
        fs::remove_dir_all(imp2.path.join(PARITY_TMP)).unwrap();
        fs::create_dir_all(imp2.path.join(PARITY_SIDECAR)).unwrap();
        assert_eq!(
            parity_create(&cfg2, &imp2.plan_id, 20).unwrap_err().code,
            "unsafe_vault_path"
        );
        fs::remove_dir_all(imp2.path.join(PARITY_SIDECAR)).unwrap();
        // Verify parity_repair refuses renaming when reconstructed bytes fail bundle manifest hash.
        let created2 = parity_create(&cfg2, &imp2.plan_id, 20).unwrap();
        let orig_bytes = fs::read(imp2.path.join("a.bin")).unwrap();
        let mut bad_bytes = orig_bytes.clone();
        bad_bytes[0] ^= 0xFF;
        fs::write(imp2.path.join("a.bin"), &bad_bytes).unwrap();
        let bp = imp2.path.join(seal::BUNDLE_NAME);
        let mut bun: serde_json::Value = serde_json::from_slice(&fs::read(&bp).unwrap()).unwrap();
        bun["files"][0]["sha256"] = serde_json::json!("0".repeat(64));
        fs::write(&bp, serde_json::to_vec(&bun).unwrap()).unwrap();
        assert!(created2.sidecar_path.is_file());
        assert_eq!(
            parity_repair(&cfg2, &imp2.plan_id).unwrap_err().code,
            "parity_unrecoverable"
        );
        // Original file was left untouched because verification failed before rename.
        assert_eq!(fs::read(imp2.path.join("a.bin")).unwrap(), bad_bytes);

        // Additional header parameter guards and zero-payload check.
        assert_eq!(
            load_and_verify_sidecar(&created2.sidecar_path, &imp2.plan_id, 0)
                .unwrap_err()
                .code,
            "parity_corrupted"
        );
        let good_hdr = ParityHeader {
            plan_id: "a".repeat(64),
            k: 4,
            m: 2,
            shard_bytes: 256,
            stripe_count: 1,
            total_payload_bytes: 512,
        };
        let mut h_k17 = encode_header(&good_hdr);
        h_k17[76] = 17;
        assert_eq!(decode_header(&h_k17).unwrap_err().code, "parity_corrupted");
        let mut h_s128 = encode_header(&good_hdr);
        h_s128[78..82].copy_from_slice(&128_u32.to_le_bytes());
        assert_eq!(decode_header(&h_s128).unwrap_err().code, "parity_corrupted");
        let mut h_zero = encode_header(&good_hdr);
        h_zero[82..90].copy_from_slice(&0_u64.to_le_bytes());
        assert_eq!(decode_header(&h_zero).unwrap_err().code, "parity_corrupted");
        let mut h_many = encode_header(&good_hdr);
        h_many[82..90].copy_from_slice(&MAX_TOTAL_SHARDS.to_le_bytes());
        assert_eq!(decode_header(&h_many).unwrap_err().code, "parity_corrupted");

        // Complete deletion and truncation of a single-shard-recoverable payload repair cleanly.
        let small_dir = tempfile::tempdir().unwrap();
        let sr = fs::canonicalize(small_dir.path()).unwrap();
        let mut scfg = Config::default_for(sr.join("catalog"), sr.join("primary"));
        scfg.storage.min_free_bytes = 1024;
        crate::vault::initialize(&scfg).unwrap();
        let ssrc = sr.join("src");
        fs::create_dir_all(&ssrc).unwrap();
        let pa: Vec<u8> = (0..1024).map(|i| (i * 13 % 251) as u8).collect();
        let pb = vec![0x42u8; 256];
        fs::write(ssrc.join("a.bin"), &pa).unwrap();
        fs::write(ssrc.join("b.bin"), &pb).unwrap();
        let simp = crate::vault::import_baseline(
            &scfg,
            &ssrc,
            "example/small",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        parity_create(&scfg, &simp.plan_id, 50).unwrap();
        let b_path = simp.path.join("b.bin");
        fs::remove_file(&b_path).unwrap();
        assert_eq!(
            parity_repair(&scfg, &simp.plan_id).unwrap().status,
            "repaired"
        );
        assert_eq!(fs::read(&b_path).unwrap(), pb);
        fs::write(&b_path, &pb[..100]).unwrap();
        assert_eq!(
            parity_repair(&scfg, &simp.plan_id).unwrap().status,
            "repaired"
        );
        assert_eq!(fs::read(&b_path).unwrap(), pb);
    }
}
