//! Move to Recycle Bin, never as a silent permanent deletion.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK};
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, SHQueryRecycleBinW, FOF_ALLOWUNDO, FOF_NO_UI, FOF_WANTNUKEWARNING, FO_DELETE,
    SHFILEOPSTRUCTW, SHQUERYRBINFO,
};

use crate::recycle_bin;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Whether the drive of `root` has a Recycle Bin. Windows deletes
/// permanently on drives without one (network shares, USB sticks), so
/// those are refused before anything happens.
fn has_recycle_bin(root: &Path) -> bool {
    let r = wide(root);
    // SAFETY: a valid NUL-terminated wide string.
    let kind = unsafe { GetDriveTypeW(r.as_ptr()) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_RAMDISK) {
        return false;
    }
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    // SAFETY: a valid root string and a sized out-structure.
    unsafe { SHQueryRecycleBinW(r.as_ptr(), &mut info) == 0 }
}

/// Move `path` to the Recycle Bin. Returns where it is in the bin (the
/// `$R…` item, for undo) when that can be found. A drive without a bin
/// is `Unsupported` ("use Delete Immediately instead"). Should Windows
/// want to delete permanently anyway (too big for the bin), it asks
/// first instead of doing so silently; a "no" is `Interrupted`.
pub fn trash_item(path: &Path) -> io::Result<Option<PathBuf>> {
    let root = nf_core::space::space_info(path)?.mount_point;
    if !has_recycle_bin(&root) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this drive has no Recycle Bin",
        ));
    }
    // A list of paths, each NUL-terminated, ending with one more NUL.
    let mut from = wide(path);
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NO_UI | FOF_WANTNUKEWARNING) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // SAFETY: a fully initialised structure whose strings outlive the call.
    let code = unsafe { SHFileOperationW(&mut operation) };
    if operation.fAnyOperationsAborted != 0 {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    if code != 0 {
        return Err(io::Error::other(format!(
            "Windows couldn't move it to the Recycle Bin (code {code:#x})"
        )));
    }
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(io::Error::other("it is still there after the move"));
    }
    Ok(recycle_bin::recycled_location(&root, path))
}

/// Aliases (shortcuts) are not made on Windows yet.
pub fn write_alias(_target: &Path, _alias: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Windows has no colour labels.
pub fn set_label(_path: &Path, _label: u8) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
