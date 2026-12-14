//! Windows volume probe. The main crate forbids unsafe code, so the Win32
//! calls live here. Other platforms do not call this crate.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsVolume {
    pub kind: String,
    pub read_only: bool,
    pub remote: bool,
    pub root: String,
    pub serial: u32,
}

#[cfg(windows)]
const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;
#[cfg(windows)]
const DRIVE_REMOTE: u32 = 4;

/// Name the filesystem of an existing path. A remote drive stays remote even
/// when Windows reports the server's filesystem name, often NTFS.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn probe(path: &Path) -> std::io::Result<WindowsVolume> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.len() >= 32_767 || wide.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "volume path length is not usable",
        ));
    }
    wide.push(0);
    let mut root = vec![0u16; 32_768];
    let found = unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if found == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let root_len = root.iter().position(|unit| *unit == 0).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "volume root was not terminated",
        )
    })?;
    if root_len == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "volume root was empty",
        ));
    }
    let mut name = [0u16; 64];
    let mut serial = 0u32;
    let mut flags = 0u32;
    let described = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            &mut flags,
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if described == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let name_len = name.iter().position(|unit| *unit == 0).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "filesystem name was not terminated",
        )
    })?;
    let kind = std::ffi::OsString::from_wide(&name[..name_len])
        .to_string_lossy()
        .trim()
        .to_ascii_lowercase();
    if kind.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "volume returned an empty filesystem name",
        ));
    }
    let drive = unsafe { GetDriveTypeW(root.as_ptr()) };
    let root_text = std::ffi::OsString::from_wide(&root[..root_len])
        .to_string_lossy()
        .to_ascii_lowercase();
    Ok(WindowsVolume {
        kind,
        read_only: flags & FILE_READ_ONLY_VOLUME != 0,
        remote: drive == DRIVE_REMOTE,
        root: root_text,
        serial,
    })
}

#[cfg(not(windows))]
pub fn probe(path: &Path) -> std::io::Result<WindowsVolume> {
    let _ = path;
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the volume probe is only built on windows",
    ))
}

/// Identify a directory across preview and confirmation, including on ReFS.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn directory_id(path: &Path) -> std::io::Result<(u64, [u8; 16])> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FileIdInfo,
        GetFileInformationByHandleEx,
    };

    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: dir owns the handle throughout this call. FileIdInfo writes
    // exactly one FILE_ID_INFO into the supplied, aligned output buffer.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            dir.as_raw_handle(),
            FileIdInfo,
            std::ptr::from_mut(&mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}
