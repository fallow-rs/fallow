//! File opens on Windows that follow no link and open no device.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Component, Path, PathBuf};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_NAME_NORMALIZED, FILE_TYPE_DISK,
    FileAttributeTagInfo, FileIdInfo, GetFileInformationByHandleEx, GetFileType,
    GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};

const SEPARATOR: u16 = b'\\' as u16;

/// Whether a reparse point with the tag `tag` holds the data of a file in
/// another form, such as a cloud placeholder or a compressed file. A filter
/// driver gives the data on a normal open. Every other tag, such as a symlink
/// or a junction, can lead to another place.
const fn is_data_tag(tag: u32) -> bool {
    const IO_REPARSE_TAG_DEDUP: u32 = 0x8000_0013;
    const IO_REPARSE_TAG_WOF: u32 = 0x8000_0017;
    const IO_REPARSE_TAG_PROJFS: u32 = 0x9000_001C;
    /// `IO_REPARSE_TAG_CLOUD` to `IO_REPARSE_TAG_CLOUD_F` differ in the bits
    /// that [`CLOUD_MASK`] clears.
    const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
    const CLOUD_MASK: u32 = 0xFFFF_0FFF;
    matches!(
        tag,
        IO_REPARSE_TAG_DEDUP | IO_REPARSE_TAG_WOF | IO_REPARSE_TAG_PROJFS
    ) || tag & CLOUD_MASK == IO_REPARSE_TAG_CLOUD
}

fn handle(file: &File) -> HANDLE {
    file.as_raw_handle().cast()
}

/// Refuse a named pipe, a console and a serial port.
#[expect(unsafe_code, reason = "the file type requires a Win32 FFI call")]
pub fn ensure_disk_file(file: &File) -> Result<()> {
    // SAFETY: `file` owns the handle and lives for the call.
    let kind = unsafe { GetFileType(handle(file)) };
    if kind == FILE_TYPE_DISK {
        Ok(())
    } else {
        Err(Error::new(
            ErrorKind::InvalidInput,
            "target path does not name a file on a disk",
        ))
    }
}

/// Fill `info` with the information `class` of the open `file`.
///
/// # Safety
///
/// `T` must be the plain structure that Windows writes for `class`.
#[expect(
    unsafe_code,
    reason = "the information of an open file requires a Win32 FFI call"
)]
unsafe fn read_info<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, info: &mut T) -> Result<()> {
    let size = u32::try_from(size_of::<T>()).map_err(Error::other)?;
    // SAFETY: `file` owns the handle. `info` is writable for `size` bytes, and
    // the caller guarantees that `class` writes a `T`.
    let ok = unsafe {
        GetFileInformationByHandleEx(handle(file), class, std::ptr::from_mut(info).cast(), size)
    };
    if ok == 0 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}

#[expect(
    unsafe_code,
    reason = "the reparse tag of an open file requires a Win32 FFI call"
)]
fn reparse_tag(file: &File) -> Result<u32> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO {
        FileAttributes: 0,
        ReparseTag: 0,
    };
    // SAFETY: `FileAttributeTagInfo` writes a `FILE_ATTRIBUTE_TAG_INFO`.
    unsafe { read_info(file, FileAttributeTagInfo, &mut info) }?;
    Ok(info.ReparseTag)
}

/// The volume and the file number of the open `file`.
#[expect(
    unsafe_code,
    reason = "the identity of an open file requires a Win32 FFI call"
)]
fn file_id(file: &File) -> Result<(u64, [u8; 16])> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: `FileIdInfo` writes a `FILE_ID_INFO`.
    unsafe { read_info(file, FileIdInfo, &mut info) }?;
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

/// Open the file at `path` for reading, and refuse a link at its last
/// component and a device.
pub fn open_no_follow(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    ensure_disk_file(&file)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(file);
    }
    if !is_data_tag(reparse_tag(&file)?) {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "target path is a link",
        ));
    }
    // The first handle reads the placeholder and not the data. The second
    // open gives the data, and must reach the same file.
    let expected = file_id(&file)?;
    drop(file);
    let file = File::open(path)?;
    ensure_disk_file(&file)?;
    if file_id(&file)? == expected {
        Ok(file)
    } else {
        Err(changed())
    }
}

fn changed() -> Error {
    Error::new(
        ErrorKind::PermissionDenied,
        "opened target changed or escaped the resolved root directory",
    )
}

/// Open `resolved_path`, which is `relative` below `canonical_root`, and
/// refuse it when the opened file is not at that path.
pub fn open_relative_inside_resolved(
    canonical_root: &Path,
    relative: &Path,
    resolved_path: &Path,
) -> Result<File> {
    if relative.as_os_str().is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "target path must name a file below the resolved root directory",
        ));
    }
    if !relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "target path contains an invalid path component",
        ));
    }
    let file = open_no_follow(resolved_path)?;
    let root: Vec<u16> = canonical_root.as_os_str().encode_wide().collect();
    // Collecting the components gives one spelling of the separators.
    let relative: Vec<u16> = relative
        .components()
        .collect::<PathBuf>()
        .as_os_str()
        .encode_wide()
        .collect();
    if is_at(&final_path(&file)?, &root, &relative)? {
        Ok(file)
    } else {
        Err(changed())
    }
}

/// The path of the open `file`, with the `\\?\` prefix.
#[expect(
    unsafe_code,
    reason = "the final path of an open file requires Win32 FFI calls"
)]
fn final_path(file: &File) -> Result<Vec<u16>> {
    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
    // SAFETY: `file` owns the handle. A null buffer with the length zero asks
    // for the required length, and the call writes nothing.
    let required =
        unsafe { GetFinalPathNameByHandleW(handle(file), std::ptr::null_mut(), 0, flags) };
    if required == 0 {
        return Err(Error::last_os_error());
    }
    let capacity = required
        .checked_add(1)
        .ok_or_else(|| Error::other("opened file final path is too long to validate"))?;
    let mut buffer = vec![0_u16; usize::try_from(capacity).map_err(Error::other)?];
    // SAFETY: `buffer` is writable for `capacity` units, and `file` owns the
    // handle.
    let written =
        unsafe { GetFinalPathNameByHandleW(handle(file), buffer.as_mut_ptr(), capacity, flags) };
    if written == 0 {
        return Err(Error::last_os_error());
    }
    if written >= capacity {
        return Err(Error::other(
            "opened file final path changed while it was being validated",
        ));
    }
    buffer.truncate(usize::try_from(written).map_err(Error::other)?);
    Ok(buffer)
}

/// `path` without its `\\?\` prefix, and whether it is on a network share. A
/// share starts with `\\?\UNC\` or with `\\`.
fn without_verbatim_prefix(path: &[u16]) -> (bool, &[u16]) {
    fn strip<'a>(path: &'a [u16], prefix: &str) -> Option<&'a [u16]> {
        let (head, rest) = path.split_at_checked(prefix.len())?;
        prefix
            .encode_utf16()
            .eq(head.iter().copied())
            .then_some(rest)
    }
    if let Some(rest) = strip(path, r"\\?\UNC\") {
        return (true, rest);
    }
    if let Some(rest) = strip(path, r"\\?\") {
        return (false, rest);
    }
    strip(path, r"\\").map_or((false, path), |rest| (true, rest))
}

/// Whether `final_path` is `relative` below `root`.
///
/// The root must match in its letter case, because a directory can be
/// case-sensitive, and then `Repo` and `REPO` are two directories. Below the
/// root a link target can spell a name in another letter case.
fn is_at(final_path: &[u16], root: &[u16], relative: &[u16]) -> Result<bool> {
    let (final_on_share, final_path) = without_verbatim_prefix(final_path);
    let (root_on_share, root) = without_verbatim_prefix(root);
    let Some(below) = final_path
        .strip_prefix(root)
        .filter(|_| final_on_share == root_on_share)
    else {
        return Ok(false);
    };
    // A drive root such as `C:\` ends with the separator already.
    let below = if root.ends_with(&[SEPARATOR]) {
        below
    } else {
        match below.split_first() {
            Some((&SEPARATOR, below)) => below,
            _ => return Ok(false),
        }
    };
    Ok(below == relative || equal_without_case(below, relative)?)
}

#[expect(
    unsafe_code,
    reason = "the case rule of Windows file names requires a Win32 FFI call"
)]
fn equal_without_case(left: &[u16], right: &[u16]) -> Result<bool> {
    let left_len = i32::try_from(left.len()).map_err(Error::other)?;
    let right_len = i32::try_from(right.len()).map_err(Error::other)?;
    // SAFETY: both slices live for the call, and the lengths are their
    // lengths.
    let comparison =
        unsafe { CompareStringOrdinal(left.as_ptr(), left_len, right.as_ptr(), right_len, 1) };
    if comparison == 0 {
        return Err(Error::last_os_error());
    }
    Ok(comparison == CSTR_EQUAL)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_final_path_matches_only_below_the_exact_root() {
        for (final_path, root, relative, expected) in [
            (r"\\?\C:\p\Repo\a.ts", r"\\?\C:\p\Repo", "a.ts", true),
            (r"\\?\C:\p\Repo\a.ts", r"C:\p\Repo", "a.ts", true),
            (r"\\?\C:\p\Repo\A.ts", r"C:\p\Repo", "a.ts", true),
            (r"\\?\C:\a.ts", r"\\?\C:\", "a.ts", true),
            (r"\\?\UNC\s\d\a.ts", r"\\s\d", "a.ts", true),
            (r"\\?\C:\p\REPO\a.ts", r"\\?\C:\p\Repo", "a.ts", false),
            (r"\\?\C:\p\Repo2\a.ts", r"\\?\C:\p\Repo", "a.ts", false),
            (r"\\?\C:\p\Repo\b.ts", r"\\?\C:\p\Repo", "a.ts", false),
            (r"\\?\UNC\C:\a.ts", r"C:", "a.ts", false),
        ] {
            let found = is_at(&wide(final_path), &wide(root), &wide(relative)).unwrap();
            assert_eq!(found, expected, "{final_path} below {root}");
        }
    }

    #[test]
    fn only_a_tag_of_file_data_is_read_through() {
        for tag in [0x9000_001A, 0x9000_F01A, 0x8000_0017, 0x8000_0013] {
            assert!(is_data_tag(tag), "{tag:#x}");
        }
        // A symlink, a junction and a WSL symlink.
        for tag in [0xA000_000C, 0xA000_0003, 0xA000_001D] {
            assert!(!is_data_tag(tag), "{tag:#x}");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_link_and_a_device_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        std::fs::write(&file, "{}").unwrap();
        assert!(open_no_follow(&file).is_ok());
        assert!(open_no_follow(Path::new(r"\\.\NUL")).is_err());
        let link = dir.path().join("link.json");
        // A link needs a privilege that a local user can lack.
        if std::os::windows::fs::symlink_file(&file, &link).is_ok() {
            let error = open_no_follow(&link).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        }
    }
}
