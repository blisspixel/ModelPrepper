//! Pure-Rust ELF64 GNU symbol-version ceiling checker.
//!
//! Ensures Linux release and CI binaries do not require glibc symbols newer
//! than the supported host baseline (for example `GLIBC_2.39` for Ubuntu 24.04
//! LTS and Debian 13 compatibility).

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::Result;

const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ELFDATA2MSB: u8 = 2;
const ELF_HEADER_SIZE: usize = 64;
const ELF64_SHDR_MIN_SIZE: usize = 64;
const ELF64_VERNEED_SIZE: usize = 16;
const ELF64_VERNAUX_SIZE: usize = 16;
const SHT_STRTAB: u32 = 3;
const SHT_GNU_VERNEED: u32 = 0x6fff_fffe;
const MAX_SHDRS: usize = 65_536;
const MAX_SECTION_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct GlibcVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl GlibcVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        fn part(s: &str) -> Option<u32> {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            if s.len() > 1 && s.starts_with('0') {
                return None;
            }
            s.parse::<u32>().ok()
        }
        let mut parts = raw.split('.');
        let major = part(parts.next()?)?;
        let minor = part(parts.next()?)?;
        let patch = match parts.next() {
            Some(p) => part(p)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for GlibcVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.patch == 0 {
            write!(f, "GLIBC_{}.{}", self.major, self.minor)
        } else {
            write!(f, "GLIBC_{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u16(self, bytes: &[u8]) -> u16 {
        let arr: [u8; 2] = bytes[..2].try_into().expect("2-byte slice");
        match self {
            Self::Little => u16::from_le_bytes(arr),
            Self::Big => u16::from_be_bytes(arr),
        }
    }

    fn u32(self, bytes: &[u8]) -> u32 {
        let arr: [u8; 4] = bytes[..4].try_into().expect("4-byte slice");
        match self {
            Self::Little => u32::from_le_bytes(arr),
            Self::Big => u32::from_be_bytes(arr),
        }
    }

    fn u64(self, bytes: &[u8]) -> u64 {
        let arr: [u8; 8] = bytes[..8].try_into().expect("8-byte slice");
        match self {
            Self::Little => u64::from_le_bytes(arr),
            Self::Big => u64::from_be_bytes(arr),
        }
    }
}

pub fn main(binary: &Path, max_glibc: &str) -> Result<()> {
    let ceiling = parse_max_arg(max_glibc)?;
    let mut file = File::open(binary).map_err(crate::io(binary.display()))?;
    let report = check_reader(&mut file, ceiling, &binary.display().to_string())?;
    match report {
        Some(highest) => println!(
            "{}: highest required glibc {highest} (limit {ceiling})",
            binary.display()
        ),
        None => println!(
            "{}: no GLIBC_* version requirements found (limit {ceiling})",
            binary.display()
        ),
    }
    Ok(())
}

fn parse_max_arg(raw: &str) -> Result<GlibcVersion> {
    let trimmed = raw.strip_prefix("GLIBC_").unwrap_or(raw);
    GlibcVersion::parse(trimmed)
        .ok_or_else(|| format!("invalid --max-glibc version '{raw}'; expected e.g. 2.39"))
}

fn read_range<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    size: u64,
    file_len: u64,
    label: &str,
) -> Result<Vec<u8>> {
    if size > MAX_SECTION_BYTES {
        return Err(format!(
            "{label}: section exceeds {MAX_SECTION_BYTES} byte limit"
        ));
    }
    let end = offset
        .checked_add(size)
        .ok_or_else(|| format!("{label}: section offset overflow"))?;
    if end > file_len {
        return Err(format!("{label}: section extends past end of file"));
    }
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| format!("{label}: seek failed: {e}"))?;
    let len = usize::try_from(size).map_err(|_| format!("{label}: section size too large"))?;
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .map_err(|e| format!("{label}: read failed: {e}"))?;
    Ok(buf)
}

fn cstr(strtab: &[u8], offset: u32, label: &str) -> Result<String> {
    let start = usize::try_from(offset).map_err(|_| format!("{label}: string offset overflow"))?;
    let rest = strtab
        .get(start..)
        .ok_or_else(|| format!("{label}: string offset out of bounds"))?;
    let nul = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| format!("{label}: unterminated string in SHT_STRTAB"))?;
    std::str::from_utf8(&rest[..nul])
        .map(ToOwned::to_owned)
        .map_err(|_| format!("{label}: non-UTF-8 string in SHT_STRTAB"))
}

pub fn check_reader<R: Read + Seek>(
    reader: &mut R,
    ceiling: GlibcVersion,
    label: &str,
) -> Result<Option<GlibcVersion>> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("{label}: seek failed: {e}"))?;
    if file_len < ELF_HEADER_SIZE as u64 {
        return Err(format!("{label}: not an ELF64 binary (file too short)"));
    }
    let header = read_range(reader, 0, ELF_HEADER_SIZE as u64, file_len, label)?;
    if header[..4] != ELF_MAGIC {
        return Err(format!("{label}: missing ELF magic header"));
    }
    if header[4] != ELFCLASS64 {
        return Err(format!("{label}: expected ELF64 binary"));
    }
    let endian = match header[5] {
        ELFDATA2LSB => Endian::Little,
        ELFDATA2MSB => Endian::Big,
        other => return Err(format!("{label}: unsupported ELF endianness {other}")),
    };

    let e_shoff = endian.u64(&header[40..48]);
    let e_shentsize = usize::from(endian.u16(&header[58..60]));
    let e_shnum_raw = usize::from(endian.u16(&header[60..62]));
    if e_shoff == 0 {
        return Ok(None);
    }
    if e_shentsize < ELF64_SHDR_MIN_SIZE {
        return Err(format!("{label}: invalid ELF64 section header entry size"));
    }

    let e_shnum = if e_shnum_raw == 0 {
        let first = read_range(reader, e_shoff, e_shentsize as u64, file_len, label)?;
        usize::try_from(endian.u64(&first[32..40]))
            .map_err(|_| format!("{label}: section header count overflow"))?
    } else {
        e_shnum_raw
    };
    if e_shnum == 0 {
        return Ok(None);
    }
    if e_shnum > MAX_SHDRS {
        return Err(format!("{label}: section header count exceeds limit"));
    }
    let table_bytes = u64::try_from(e_shnum)
        .ok()
        .and_then(|n| n.checked_mul(e_shentsize as u64))
        .ok_or_else(|| format!("{label}: section table size overflow"))?;
    let shdrs = read_range(reader, e_shoff, table_bytes, file_len, label)?;

    let mut highest: Option<GlibcVersion> = None;
    let mut violations: Vec<String> = Vec::new();

    for idx in 0..e_shnum {
        let shdr = &shdrs[idx * e_shentsize..(idx + 1) * e_shentsize];
        let sh_type = endian.u32(&shdr[4..8]);
        if sh_type != SHT_GNU_VERNEED {
            continue;
        }
        let sh_offset = endian.u64(&shdr[24..32]);
        let sh_size = endian.u64(&shdr[32..40]);
        let sh_link = usize::try_from(endian.u32(&shdr[40..44]))
            .map_err(|_| format!("{label}: SHT_GNU_VERNEED sh_link overflow"))?;
        if sh_link >= e_shnum {
            return Err(format!("{label}: SHT_GNU_VERNEED sh_link out of range"));
        }
        let link_shdr = &shdrs[sh_link * e_shentsize..(sh_link + 1) * e_shentsize];
        if endian.u32(&link_shdr[4..8]) != SHT_STRTAB {
            return Err(format!(
                "{label}: SHT_GNU_VERNEED sh_link is not SHT_STRTAB"
            ));
        }
        let str_off = endian.u64(&link_shdr[24..32]);
        let str_size = endian.u64(&link_shdr[32..40]);
        let verneed = read_range(reader, sh_offset, sh_size, file_len, label)?;
        let strtab = read_range(reader, str_off, str_size, file_len, label)?;

        let mut visited_need = BTreeSet::new();
        let mut need_off: usize = 0;
        while !verneed.is_empty() {
            if !visited_need.insert(need_off) {
                return Err(format!("{label}: cyclic Elf64_Verneed offset"));
            }
            let need_end = need_off
                .checked_add(ELF64_VERNEED_SIZE)
                .ok_or_else(|| format!("{label}: Elf64_Verneed offset overflow"))?;
            let entry = verneed
                .get(need_off..need_end)
                .ok_or_else(|| format!("{label}: truncated Elf64_Verneed entry"))?;
            let vn_cnt = endian.u16(&entry[2..4]);
            let vn_file = endian.u32(&entry[4..8]);
            let vn_aux = usize::try_from(endian.u32(&entry[8..12]))
                .map_err(|_| format!("{label}: vn_aux overflow"))?;
            let vn_next = usize::try_from(endian.u32(&entry[12..16]))
                .map_err(|_| format!("{label}: vn_next overflow"))?;
            let soname = cstr(&strtab, vn_file, label)?;

            if vn_cnt > 0 {
                let mut visited_aux = BTreeSet::new();
                let mut aux_off = need_off
                    .checked_add(vn_aux)
                    .ok_or_else(|| format!("{label}: Elf64_Vernaux start overflow"))?;
                for i in 0..vn_cnt {
                    if !visited_aux.insert(aux_off) {
                        return Err(format!("{label}: cyclic Elf64_Vernaux offset"));
                    }
                    let aux_end = aux_off
                        .checked_add(ELF64_VERNAUX_SIZE)
                        .ok_or_else(|| format!("{label}: Elf64_Vernaux offset overflow"))?;
                    let aux = verneed
                        .get(aux_off..aux_end)
                        .ok_or_else(|| format!("{label}: truncated Elf64_Vernaux entry"))?;
                    let vna_name = endian.u32(&aux[8..12]);
                    let vna_next = usize::try_from(endian.u32(&aux[12..16]))
                        .map_err(|_| format!("{label}: vna_next overflow"))?;
                    let ver_name = cstr(&strtab, vna_name, label)?;
                    if let Some(rest) = ver_name.strip_prefix("GLIBC_") {
                        let parsed = GlibcVersion::parse(rest).ok_or_else(|| {
                            format!("{label}: unexpected glibc version requirement '{ver_name}' in {soname}")
                        })?;
                        highest = Some(highest.map_or(parsed, |prev| prev.max(parsed)));
                        if parsed > ceiling {
                            violations.push(format!("{soname} requires {ver_name}"));
                        }
                    }
                    if i + 1 < vn_cnt {
                        if vna_next == 0 {
                            return Err(format!(
                                "{label}: premature zero vna_next before vn_cnt reached"
                            ));
                        }
                        aux_off = aux_off
                            .checked_add(vna_next)
                            .ok_or_else(|| format!("{label}: Elf64_Vernaux step overflow"))?;
                    }
                }
            }

            if vn_next == 0 {
                break;
            }
            need_off = need_off
                .checked_add(vn_next)
                .ok_or_else(|| format!("{label}: Elf64_Verneed step overflow"))?;
        }
    }

    if !violations.is_empty() {
        return Err(format!(
            "{label} exceeds glibc ceiling {ceiling}: {}",
            violations.join(", ")
        ));
    }
    Ok(highest)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn build_synthetic_elf(entries: &[(&str, &[&str])], corrupt_cyclic: bool) -> Vec<u8> {
        let mut strtab = vec![0u8];
        let mut add_str = |s: &str| -> u32 {
            let off = u32::try_from(strtab.len()).unwrap();
            strtab.extend_from_slice(s.as_bytes());
            strtab.push(0);
            off
        };

        let mut verneed = Vec::new();
        for (i, (soname, vers)) in entries.iter().enumerate() {
            let file_off = add_str(soname);
            let aux_start = if vers.is_empty() { 0u32 } else { 16u32 };
            let next_need = if i + 1 < entries.len() {
                16 + u32::try_from(vers.len() * 16).unwrap()
            } else {
                0
            };
            verneed.extend_from_slice(&1u16.to_le_bytes());
            verneed.extend_from_slice(&u16::try_from(vers.len()).unwrap().to_le_bytes());
            verneed.extend_from_slice(&file_off.to_le_bytes());
            verneed.extend_from_slice(&aux_start.to_le_bytes());
            verneed.extend_from_slice(&next_need.to_le_bytes());

            for (j, ver) in vers.iter().enumerate() {
                let ver_off = add_str(ver);
                let vna_next = if corrupt_cyclic {
                    0u32
                } else if j + 1 < vers.len() {
                    16u32
                } else {
                    0u32
                };
                verneed.extend_from_slice(&0u32.to_le_bytes());
                verneed.extend_from_slice(&0u16.to_le_bytes());
                verneed.extend_from_slice(&0u16.to_le_bytes());
                verneed.extend_from_slice(&ver_off.to_le_bytes());
                verneed.extend_from_slice(&vna_next.to_le_bytes());
            }
        }
        if corrupt_cyclic && entries.len() == 1 {
            // Force a self-loop in Elf64_Verneed if vn_cnt == 0.
            let len = verneed.len();
            verneed[len - 4..].copy_from_slice(&0u32.to_le_bytes());
        }

        let strtab_off = ELF_HEADER_SIZE as u64;
        let verneed_off = strtab_off + strtab.len() as u64;
        let shoff = verneed_off + verneed.len() as u64;

        let mut buf = Vec::new();
        buf.extend_from_slice(&ELF_MAGIC);
        buf.push(ELFCLASS64);
        buf.push(ELFDATA2LSB);
        buf.extend_from_slice(&[1, 0, 0]);
        buf.extend_from_slice(&[0u8; 7]);
        buf.extend_from_slice(&3u16.to_le_bytes()); // e_type
        buf.extend_from_slice(&62u16.to_le_bytes()); // e_machine
        buf.extend_from_slice(&1u32.to_le_bytes()); // e_version
        buf.extend_from_slice(&0u64.to_le_bytes()); // e_entry
        buf.extend_from_slice(&0u64.to_le_bytes()); // e_phoff
        buf.extend_from_slice(&shoff.to_le_bytes()); // e_shoff
        buf.extend_from_slice(&0u32.to_le_bytes()); // e_flags
        buf.extend_from_slice(&64u16.to_le_bytes()); // e_ehsize
        buf.extend_from_slice(&0u16.to_le_bytes()); // e_phentsize
        buf.extend_from_slice(&0u16.to_le_bytes()); // e_phnum
        buf.extend_from_slice(&64u16.to_le_bytes()); // e_shentsize
        buf.extend_from_slice(&3u16.to_le_bytes()); // e_shnum
        buf.extend_from_slice(&0u16.to_le_bytes()); // e_shstrndx
        assert_eq!(buf.len(), ELF_HEADER_SIZE);

        buf.extend_from_slice(&strtab);
        buf.extend_from_slice(&verneed);

        // Section 0: NULL
        buf.extend_from_slice(&[0u8; 64]);

        // Section 1: SHT_STRTAB
        let mut sh1 = [0u8; 64];
        sh1[4..8].copy_from_slice(&SHT_STRTAB.to_le_bytes());
        sh1[24..32].copy_from_slice(&strtab_off.to_le_bytes());
        sh1[32..40].copy_from_slice(&(strtab.len() as u64).to_le_bytes());
        buf.extend_from_slice(&sh1);

        // Section 2: SHT_GNU_VERNEED
        let mut sh2 = [0u8; 64];
        sh2[4..8].copy_from_slice(&SHT_GNU_VERNEED.to_le_bytes());
        sh2[24..32].copy_from_slice(&verneed_off.to_le_bytes());
        sh2[32..40].copy_from_slice(&(verneed.len() as u64).to_le_bytes());
        sh2[40..44].copy_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&sh2);

        buf
    }

    #[test]
    fn allows_glibc_at_or_below_ceiling_and_orders_numerically() {
        let ceiling = parse_max_arg("2.39").unwrap();
        let elf = build_synthetic_elf(
            &[
                ("libc.so.6", &["GLIBC_2.9", "GLIBC_2.39", "GLIBC_2.2.5"]),
                ("libm.so.6", &["GLIBC_2.38"]),
            ],
            false,
        );
        let highest = check_reader(&mut Cursor::new(elf), ceiling, "test").unwrap();
        assert_eq!(
            highest,
            Some(GlibcVersion {
                major: 2,
                minor: 39,
                patch: 0
            })
        );
    }

    #[test]
    fn rejects_glibc_above_ceiling_naming_library_and_version() {
        let ceiling = parse_max_arg("2.39").unwrap();
        let elf = build_synthetic_elf(
            &[
                ("libc.so.6", &["GLIBC_2.34"]),
                ("libm.so.6", &["GLIBC_2.43"]),
            ],
            false,
        );
        let err = check_reader(&mut Cursor::new(elf), ceiling, "modelprepper-desktop").unwrap_err();
        assert!(err.contains("libm.so.6 requires GLIBC_2.43"), "{err}");
    }

    #[test]
    fn handles_no_verneed_and_rejects_malformed_or_cyclic_inputs() {
        assert!(parse_max_arg("2.39").is_ok());
        assert!(parse_max_arg("GLIBC_2.39.1").is_ok());
        assert!(parse_max_arg("bad").is_err());
        assert!(parse_max_arg("2.09").is_err());

        let ceiling = parse_max_arg("2.39").unwrap();
        let empty_elf = build_synthetic_elf(&[], false);
        assert_eq!(
            check_reader(&mut Cursor::new(empty_elf), ceiling, "empty").unwrap(),
            None
        );

        assert!(check_reader(&mut Cursor::new(b"short"), ceiling, "short").is_err());
        let mut not_elf = vec![0u8; 64];
        not_elf[0] = b'X';
        assert!(check_reader(&mut Cursor::new(not_elf), ceiling, "magic").is_err());

        let bad_aux = build_synthetic_elf(&[("libm.so.6", &["GLIBC_2.29", "GLIBC_2.35"])], true);
        assert!(check_reader(&mut Cursor::new(bad_aux), ceiling, "aux").is_err());

        let mut truncated = build_synthetic_elf(&[("libc.so.6", &["GLIBC_2.39"])], false);
        truncated.truncate(truncated.len() - 10);
        assert!(check_reader(&mut Cursor::new(truncated), ceiling, "trunc").is_err());
    }
}
