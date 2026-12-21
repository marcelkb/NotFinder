//! File flags, modes and owners as macOS keeps them.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::bulk::{SF_DATALESS, UF_HIDDEN};

/// Flagged hidden (`chflags hidden`, e.g. ~/Library). Dot names are the
/// caller's business.
pub fn hidden_meta(meta: &Metadata) -> bool {
    std::os::macos::fs::MetadataExt::st_flags(meta) & UF_HIDDEN != 0
}

/// An online-only cloud placeholder (`SF_DATALESS`): its contents are not
/// on disk.
pub fn dataless_meta(meta: &Metadata) -> bool {
    std::os::macos::fs::MetadataExt::st_flags(meta) & SF_DATALESS != 0
}

/// The whole `st_mode` (type and permission bits).
pub fn mode(meta: &Metadata) -> u32 {
    meta.mode()
}

/// Owner and group ids.
pub fn owner_ids(meta: &Metadata) -> (u32, u32) {
    (meta.uid(), meta.gid())
}

/// The id of the user running NotFinder.
pub fn user_id() -> u32 {
    // SAFETY: getuid has no preconditions and can't fail.
    unsafe { libc::getuid() }
}

/// A path from raw bytes (as `mdfind` prints them).
pub fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

/// Open a file for reading without following a symlink at `path`.
pub fn open_no_follow(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// Read `file` past the file cache (`F_NOCACHE`), so hashing a whole disk
/// doesn't push everything else out of memory.
pub fn read_past_cache(file: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: a valid descriptor; F_NOCACHE only changes caching.
    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
}

pub fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r writes into `pwd` and `buf`, which outlive the call.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() || pwd.pw_name.is_null() {
        return None;
    }
    // SAFETY: pw_name points into `buf` and is NUL-terminated.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
    Some(name.to_string_lossy().into_owned())
}

pub fn group_name(gid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::group = std::ptr::null_mut();
    // SAFETY: getgrgid_r writes into `grp` and `buf`, which outlive the call.
    let rc = unsafe { libc::getgrgid_r(gid, &mut grp, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() || grp.gr_name.is_null() {
        return None;
    }
    // SAFETY: gr_name points into `buf` and is NUL-terminated.
    let name = unsafe { std::ffi::CStr::from_ptr(grp.gr_name) };
    Some(name.to_string_lossy().into_owned())
}

/// Check the FinderInfo extended attribute for the `kHasCustomIcon` flag.
pub fn has_custom_icon(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    const K_HAS_CUSTOM_ICON: u16 = 0x0400;
    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let name = c"com.apple.FinderInfo";
    let mut buf = [0u8; 32];
    // SAFETY: both strings are NUL-terminated and `buf` is 32 writable bytes.
    let n = unsafe {
        libc::getxattr(
            cpath.as_ptr(),
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    n >= 10 && u16::from_be_bytes([buf[8], buf[9]]) & K_HAS_CUSTOM_ICON != 0
}
