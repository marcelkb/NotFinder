//! Drives: free space, type and label, from the drive letters.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};

use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, GetVolumePathNameW,
};
use windows_sys::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOTE, DRIVE_REMOVABLE};

use super::wide_path;
use crate::space::SpaceInfo;
use crate::volumes::Volume;

/// Wide strings the API fills (volume paths, labels) are at most this long.
const NAME_LEN: usize = 261;

fn from_wide(buffer: &[u16]) -> OsString {
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    OsString::from_wide(&buffer[..len])
}

/// The root of the volume that holds `path` (`C:\`, a share root, or a
/// folder a drive is mounted on).
fn volume_root(path: &Path) -> io::Result<PathBuf> {
    let p = wide_path(path);
    let mut root = [0u16; NAME_LEN];
    // SAFETY: valid input string and an output buffer of the size given.
    let ok = unsafe { GetVolumePathNameW(p.as_ptr(), root.as_mut_ptr(), NAME_LEN as u32) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let root = from_wide(&root).to_string_lossy().into_owned();
    // A long path comes back with the prefix it was asked with.
    let root = match root.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.to_string(),
        },
        None => root,
    };
    Ok(PathBuf::from(root))
}

/// Label, file system name and flags of the volume at `root`.
fn volume_information(root: &Path) -> io::Result<(String, String, u32)> {
    let r = wide_path(root);
    let mut label = [0u16; NAME_LEN];
    let mut fs_name = [0u16; NAME_LEN];
    let mut flags = 0u32;
    // SAFETY: valid root string, buffers of the sizes given, null for the
    // values not asked for.
    let ok = unsafe {
        GetVolumeInformationW(
            r.as_ptr(),
            label.as_mut_ptr(),
            NAME_LEN as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut flags,
            fs_name.as_mut_ptr(),
            NAME_LEN as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        from_wide(&label).to_string_lossy().into_owned(),
        from_wide(&fs_name).to_string_lossy().into_owned(),
        flags,
    ))
}

fn drive_type(root: &Path) -> u32 {
    let r = wide_path(root);
    // SAFETY: a valid NUL-terminated wide string.
    unsafe { GetDriveTypeW(r.as_ptr()) }
}

/// Space and type of the volume that holds `path`.
pub fn space_info(path: &Path) -> io::Result<SpaceInfo> {
    let root = volume_root(path)?;
    let p = wide_path(path);
    let (mut available, mut total) = (0u64, 0u64);
    // SAFETY: a valid path and valid out-parameters; null for the total
    // free bytes, which aren't needed.
    let ok = unsafe {
        GetDiskFreeSpaceExW(p.as_ptr(), &mut available, &mut total, std::ptr::null_mut())
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let (_, fs_type, flags) = volume_information(&root)?;
    Ok(SpaceInfo {
        total,
        available,
        is_local: drive_type(&root) != DRIVE_REMOTE,
        read_only: flags & FILE_READ_ONLY_VOLUME != 0,
        mount_point: root,
        fs_type,
    })
}

/// The root of every drive letter in use (`C:\`, `D:\`, …).
fn drive_roots() -> Vec<PathBuf> {
    // SAFETY: no arguments; a bit mask of the drive letters in use.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| PathBuf::from(format!("{}:\\", char::from(b'A' + bit))))
        .collect()
}

/// The drive Windows runs from (`C:\` on most computers).
pub(super) fn system_drive() -> PathBuf {
    let letter = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    PathBuf::from(format!("{letter}\\"))
}

/// The local drives besides the system drive (other disks, USB sticks)
/// that can be written to.
pub fn local_drives() -> Vec<PathBuf> {
    let system = system_drive();
    drive_roots()
        .into_iter()
        .filter(|root| *root != system)
        .filter(|root| matches!(drive_type(root), DRIVE_FIXED | DRIVE_REMOVABLE))
        .filter(|root| {
            volume_information(root).is_ok_and(|(_, _, flags)| flags & FILE_READ_ONLY_VOLUME == 0)
        })
        .collect()
}

/// Whether `path` is the root of a drive (`C:\`) or of a network share
/// (`\\server\share\`).
pub fn is_volume_root(path: &Path) -> bool {
    let mut components = path.components();
    let prefix_is_root = matches!(
        components.next(),
        Some(Component::Prefix(prefix)) if matches!(
            prefix.kind(),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)
        )
    );
    prefix_is_root && components.next() == Some(Component::RootDir) && components.next().is_none()
}

/// Windows has no mounts that Explorer hides the way Finder hides
/// `nobrowse` ones.
pub fn is_no_browse(_path: &Path) -> bool {
    false
}

/// Every drive letter in use, the system drive first, each named like
/// Explorer names it ("Data (D:)", "Local Disk (C:)").
pub fn list_volumes() -> Vec<Volume> {
    let system = system_drive();
    let mut all: Vec<Volume> = drive_roots()
        .into_iter()
        .filter(|root| {
            matches!(
                drive_type(root),
                DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_REMOTE
            )
        })
        .map(|root| {
            let letter = root.to_string_lossy().trim_end_matches('\\').to_string();
            let label = volume_information(&root)
                .map(|(label, _, _)| label)
                .unwrap_or_default();
            let label = if label.is_empty() {
                "Local Disk".into()
            } else {
                label
            };
            Volume {
                name: format!("{label} ({letter})"),
                is_boot: root == system,
                path: root,
            }
        })
        .collect();
    all.sort_by_key(|volume| !volume.is_boot);
    all
}
