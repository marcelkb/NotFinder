//! Volume facts from `statfs`/`getfsstat`.

use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::space::SpaceInfo;

/// `statfs` for `path`.
pub fn space_info(path: &Path) -> io::Result<SpaceInfo> {
    let cpath = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: `cpath` is NUL-terminated and `buf` is a valid out-parameter.
    let mut buf: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(cpath.as_ptr(), &mut buf) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let block = buf.f_bsize as u64;
    // SAFETY: statfs fills these fixed-size arrays with NUL-terminated strings.
    let mount_point = unsafe { CStr::from_ptr(buf.f_mntonname.as_ptr()) };
    let fs_type = unsafe { CStr::from_ptr(buf.f_fstypename.as_ptr()) };
    Ok(SpaceInfo {
        total: buf.f_blocks.saturating_mul(block),
        available: buf.f_bavail.saturating_mul(block),
        is_local: buf.f_flags & libc::MNT_LOCAL as u32 != 0,
        read_only: buf.f_flags & libc::MNT_RDONLY as u32 != 0,
        mount_point: PathBuf::from(std::ffi::OsStr::from_bytes(mount_point.to_bytes())),
        fs_type: fs_type.to_string_lossy().into_owned(),
    })
}

/// The mount points of the local drives under `/Volumes` (external disks,
/// USB sticks, disk images) that can be written to and that Finder shows.
/// Answers from what the system already knows (`MNT_NOWAIT`), so a drive
/// or share that stopped answering doesn't hold it up.
pub fn local_drives() -> Vec<PathBuf> {
    // SAFETY: a null buffer asks for the number of mounts only.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let Ok(count) = usize::try_from(count) else {
        return Vec::new();
    };
    // A few spare slots for drives mounted meanwhile.
    // SAFETY: all-zero bytes are a valid `statfs`.
    let mut mounts: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; count + 8];
    let bytes = std::mem::size_of_val(mounts.as_slice()) as libc::c_int;
    // SAFETY: the buffer is `bytes` long.
    let filled = unsafe { libc::getfsstat(mounts.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    mounts.truncate(usize::try_from(filled).unwrap_or(0));
    let skip = (libc::MNT_RDONLY | libc::MNT_DONTBROWSE) as u32;
    mounts
        .iter()
        .filter(|m| m.f_flags & libc::MNT_LOCAL as u32 != 0 && m.f_flags & skip == 0)
        .map(|m| {
            // SAFETY: getfsstat fills the array with a NUL-terminated string.
            let path = unsafe { CStr::from_ptr(m.f_mntonname.as_ptr()) };
            PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes()))
        })
        .filter(|path| path.parent() == Some(Path::new("/Volumes")))
        .collect()
}

/// Whether `path` is the root of a drive as the user sees it: `/` (the boot
/// volume, even though the data volume is mounted elsewhere) or a mount
/// point under `/Volumes`.
pub fn is_volume_root(path: &Path) -> bool {
    if path == Path::new("/") {
        return true;
    }
    if path.parent() != Some(Path::new("/Volumes")) {
        return false;
    }
    match space_info(path) {
        Ok(info) => info.mount_point == path,
        Err(_) => false,
    }
}

/// True for mounts Finder doesn't show (`MNT_DONTBROWSE`).
pub fn is_no_browse(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `cpath` is NUL-terminated and `buf` is a valid out-parameter.
    let mut buf: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(cpath.as_ptr(), &mut buf) };
    rc == 0 && (buf.f_flags & libc::MNT_DONTBROWSE as u32) != 0
}

/// The boot volume plus everything in `/Volumes`.
pub fn list_volumes() -> Vec<crate::volumes::Volume> {
    let root = Path::new("/Volumes");
    let items = match fs::read_dir(root) {
        Ok(read) => read
            .filter_map(|e| e.ok())
            .map(|e| {
                let path = e.path();
                let is_link = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
                let links_to_root = is_link
                    && fs::canonicalize(&path)
                        .map(|p| p == Path::new("/"))
                        .unwrap_or(false);
                let no_browse = !links_to_root && is_no_browse(&path);
                crate::volumes::VolumesDirItem {
                    name: e.file_name().to_string_lossy().into_owned(),
                    links_to_root,
                    no_browse,
                }
            })
            .collect(),
        Err(err) => {
            log::warn!("can't read /Volumes: {err}");
            Vec::new()
        }
    };
    crate::volumes::volumes_from_items(root, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_drives_are_mounts_below_volumes() {
        // Which ones depends on the Mac; the boot disk is never one.
        for drive in local_drives() {
            assert_eq!(drive.parent(), Some(Path::new("/Volumes")));
            assert!(space_info(&drive).unwrap().is_local);
        }
    }

    #[test]
    fn root_is_a_local_volume_with_space() {
        let info = space_info(Path::new("/")).expect("statfs /");
        assert!(info.total > 0);
        assert!(info.available <= info.total);
        assert!(info.is_local);
        assert_eq!(info.mount_point, Path::new("/"));
    }

    #[test]
    fn volume_roots() {
        assert!(is_volume_root(Path::new("/")));
        assert!(!is_volume_root(Path::new("/Users")));
        assert!(!is_volume_root(Path::new("/Volumes/does-not-exist-nf")));
        assert!(space_info(Path::new("/does/not/exist/nf")).is_err());
    }
}
