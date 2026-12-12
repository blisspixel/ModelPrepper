//! Minimal archive writers for release packaging and installer fixtures.
//!
//! The zip writer covers what the installers read: stored or deflated
//! entries, Unix modes in the external attributes, and a fixed 1980 date.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder};

pub struct ZipEntry<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
    /// Full Unix mode including the file type bits, such as 0o100755.
    pub mode: u32,
    pub deflate: bool,
}

/// DOS date for 1980-01-01, the earliest a zip can name.
const DOS_DATE: u16 = (1 << 5) | 1;

pub fn zip(entries: &[ZipEntry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let crc = crc32fast::hash(entry.data);
        let (method, body) = if entry.deflate {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(entry.data).expect("memory write");
            (8u16, encoder.finish().expect("memory write"))
        } else {
            (0u16, entry.data.to_vec())
        };
        let offset = u32::try_from(out.len()).expect("fixture archives stay below 4 GiB");
        let name = entry.name.as_bytes();
        let sizes = [
            u32::try_from(body.len()).expect("small entry"),
            u32::try_from(entry.data.len()).expect("small entry"),
        ];
        let name_len = u16::try_from(name.len()).expect("short name");
        // Local file header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        for value in [20u16, 0, method, 0, DOS_DATE] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&sizes[0].to_le_bytes());
        out.extend_from_slice(&sizes[1].to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&body);
        // Central directory record; version made by 3 means Unix attributes.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        for value in [(3u16 << 8) | 20, 20, 0, method, 0, DOS_DATE] {
            central.extend_from_slice(&value.to_le_bytes());
        }
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&sizes[0].to_le_bytes());
        central.extend_from_slice(&sizes[1].to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        for value in [0u16, 0, 0, 0] {
            central.extend_from_slice(&value.to_le_bytes());
        }
        central.extend_from_slice(&(entry.mode << 16).to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let count = u16::try_from(entries.len()).expect("few entries");
    let central_offset = u32::try_from(out.len()).expect("small archive");
    let central_size = u32::try_from(central.len()).expect("small archive");
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    for value in [0u16, 0, count, count] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub enum TarKind<'a> {
    File { size: u64, data: Box<dyn Read + 'a> },
    Symlink { target: &'a str },
}

pub struct TarEntry<'a> {
    pub name: &'a str,
    pub mode: u32,
    pub kind: TarKind<'a>,
}

impl<'a> TarEntry<'a> {
    pub fn file(name: &'a str, data: &'a [u8], mode: u32) -> Self {
        Self {
            name,
            mode,
            kind: TarKind::File {
                size: data.len() as u64,
                data: Box::new(data),
            },
        }
    }
}

/// A gzip-compressed ustar archive with zero timestamps and no gzip name.
pub fn tar_gz(entries: Vec<TarEntry<'_>>) -> std::io::Result<Vec<u8>> {
    let gzip = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    let mut builder = tar::Builder::new(gzip);
    for entry in entries {
        let mut header = tar::Header::new_ustar();
        header.set_mode(entry.mode);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        // Raw names: installer fixtures need `../escape`, which set_path refuses.
        set_field(&mut header.as_old_mut().name, entry.name)?;
        match entry.kind {
            TarKind::File { size, data } => {
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(size);
                header.set_cksum();
                builder.append(&header, data)?;
            }
            TarKind::Symlink { target } => {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                set_field(&mut header.as_old_mut().linkname, target)?;
                header.set_cksum();
                builder.append(&header, std::io::empty())?;
            }
        }
    }
    let gzip: GzEncoder<Vec<u8>> = builder.into_inner()?;
    gzip.finish()
}

fn set_field(field: &mut [u8; 100], value: &str) -> std::io::Result<()> {
    let bytes = value.as_bytes();
    if bytes.len() >= field.len() {
        return Err(std::io::Error::other("archive name too long"));
    }
    field.fill(0);
    field[..bytes.len()].copy_from_slice(bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_records_names_modes_and_both_methods() {
        let bytes = zip(&[
            ZipEntry {
                name: "a",
                data: b"hello",
                mode: 0o100644,
                deflate: false,
            },
            ZipEntry {
                name: "b",
                data: &[0; 4096],
                mode: 0o120777,
                deflate: true,
            },
        ]);
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let end = bytes.len() - 22;
        assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([bytes[end + 10], bytes[end + 11]]), 2);
        // The deflated zeros are far smaller than the input.
        assert!(bytes.len() < 400, "{}", bytes.len());
        let attrs = 0o120777u32 << 16;
        assert!(bytes.windows(4).any(|w| w == attrs.to_le_bytes()));
    }

    #[test]
    fn tar_gz_round_trips_files_and_links() {
        let bytes = tar_gz(vec![
            TarEntry::file("modelprepper", b"bin", 0o755),
            TarEntry::file("../escape", b"x", 0o644),
            TarEntry {
                name: "link",
                mode: 0o777,
                kind: TarKind::Symlink {
                    target: "../escape",
                },
            },
        ])
        .unwrap();
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..]));
        let found: Vec<(String, bool)> = archive
            .entries()
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.path().unwrap().display().to_string(),
                    entry.header().entry_type().is_symlink(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("modelprepper".into(), false),
                ("../escape".into(), false),
                ("link".into(), true)
            ]
        );
    }
}
