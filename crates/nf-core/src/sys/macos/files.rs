//! macOS kernel primitives for the file engine: exclusive rename
//! (`renamex_np` + `RENAME_EXCL`), `clonefile`, `copyfile` with progress
//! and cancellation, flushing, dates, file flags and identity.
//!
//! Everything here blocks; call it from a background thread.

use std::ffi::{c_char, c_int, c_void, CString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// `clonefile` flags (sys/clonefile.h).
const CLONE_NOFOLLOW: u32 = 0x0001;

/// A path as a C string; an embedded NUL is rejected with a message.
pub fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path contains an invalid character",
        )
    })
}

fn check(rc: c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Rename `from` to `to`, failing with `AlreadyExists` instead of
/// replacing anything. Volumes without exclusive rename fall back to a
/// check-then-rename that still refuses a taken name.
pub fn rename_excl(from: &Path, to: &Path) -> io::Result<()> {
    let (f, t) = (c_path(from)?, c_path(to)?);
    // SAFETY: both arguments are valid NUL-terminated paths.
    let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOTSUP) | Some(libc::EINVAL) if !is_bad_target(from, to) => {
            if std::fs::symlink_metadata(to).is_ok() {
                return Err(io::Error::from_raw_os_error(libc::EEXIST));
            }
            // SAFETY: as above.
            check(unsafe { libc::rename(f.as_ptr(), t.as_ptr()) })
        }
        _ => Err(err),
    }
}

/// `EINVAL` also means "a folder into itself"; never fall back then.
fn is_bad_target(from: &Path, to: &Path) -> bool {
    to.starts_with(from)
}

/// Exclusive rename that also works for a folder its owner can't write:
/// macOS refuses to rename such a folder, so the owner gets write
/// permission for the rename and the original mode is restored right
/// afterwards (Finder does the same).
pub fn rename_excl_any(from: &Path, to: &Path) -> io::Result<()> {
    match rename_excl(from, to) {
        Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
            let meta = std::fs::symlink_metadata(from)?;
            let mode = meta.permissions().mode();
            if !meta.is_dir() || mode & 0o200 != 0 {
                return Err(e);
            }
            std::fs::set_permissions(from, std::fs::Permissions::from_mode(mode | 0o200))?;
            let result = rename_excl(from, to);
            let now = if result.is_ok() { to } else { from };
            let _ = std::fs::set_permissions(now, std::fs::Permissions::from_mode(mode));
            result
        }
        other => other,
    }
}

/// `clonefile` of a file or a whole folder tree (APFS). Never follows a
/// symlink at `from`; fails if `to` exists.
pub fn clone(from: &Path, to: &Path) -> io::Result<()> {
    let (f, t) = (c_path(from)?, c_path(to)?);
    // SAFETY: both arguments are valid NUL-terminated paths.
    check(unsafe { libc::clonefile(f.as_ptr(), t.as_ptr(), CLONE_NOFOLLOW) })
}

/// True for errors that mean "cloning isn't possible here, copy instead".
pub fn clone_unsupported(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(libc::EXDEV) | Some(libc::ENOTSUP) | Some(libc::EINVAL) | Some(libc::ENOSYS)
    )
}

struct CallbackContext<'a> {
    on_bytes: &'a mut dyn FnMut(u64) -> bool,
    reported: u64,
}

extern "C" fn copy_callback(
    what: c_int,
    stage: c_int,
    state: libc::copyfile_state_t,
    _src: *const c_char,
    _dst: *const c_char,
    ctx: *mut c_void,
) -> c_int {
    if what != libc::COPYFILE_COPY_DATA || stage != libc::COPYFILE_PROGRESS || ctx.is_null() {
        return libc::COPYFILE_CONTINUE;
    }
    // SAFETY: `ctx` is the `CallbackContext` passed by `copy_file`, alive for
    // the whole `copyfile` call; copyfile calls back on the same thread.
    let ctx = unsafe { &mut *(ctx as *mut CallbackContext) };
    let mut copied: libc::off_t = 0;
    // SAFETY: `state` is the live copyfile state; COPIED writes an off_t.
    unsafe {
        libc::copyfile_state_get(
            state,
            libc::COPYFILE_STATE_COPIED as u32,
            &mut copied as *mut libc::off_t as *mut c_void,
        )
    };
    let copied = copied.max(0) as u64;
    let delta = copied.saturating_sub(ctx.reported);
    ctx.reported = copied;
    if (ctx.on_bytes)(delta) {
        libc::COPYFILE_CONTINUE
    } else {
        libc::COPYFILE_QUIT
    }
}

/// Copy one file or symlink (not followed) to `to`, which must not exist,
/// with all metadata (extended attributes, ACLs, mode, flags, dates).
/// Clones where the volume allows it. `on_bytes` receives copied byte
/// deltas while data is copied and returns `false` to cancel (the error is
/// then `Interrupted`). Returns how many bytes were reported through
/// `on_bytes` (none after a clone), so the caller can count the rest.
pub fn copy_file(from: &Path, to: &Path, on_bytes: &mut dyn FnMut(u64) -> bool) -> io::Result<u64> {
    let (f, t) = (c_path(from)?, c_path(to)?);
    let mut ctx = CallbackContext {
        on_bytes,
        reported: 0,
    };
    // SAFETY: the state is freed below; the callback and its context stay
    // valid for the duration of the copyfile call.
    unsafe {
        let state = libc::copyfile_state_alloc();
        // The status callback is passed as the function pointer itself.
        let callback: extern "C" fn(
            c_int,
            c_int,
            libc::copyfile_state_t,
            *const c_char,
            *const c_char,
            *mut c_void,
        ) -> c_int = copy_callback;
        libc::copyfile_state_set(
            state,
            libc::COPYFILE_STATE_STATUS_CB as u32,
            callback as *const c_void,
        );
        libc::copyfile_state_set(
            state,
            libc::COPYFILE_STATE_STATUS_CTX as u32,
            &mut ctx as *mut CallbackContext as *const c_void,
        );
        let flags = libc::COPYFILE_METADATA
            | libc::COPYFILE_DATA
            | libc::COPYFILE_EXCL
            | libc::COPYFILE_NOFOLLOW
            | libc::COPYFILE_CLONE;
        let rc = libc::copyfile(f.as_ptr(), t.as_ptr(), state, flags);
        let err = (rc != 0).then(io::Error::last_os_error);
        libc::copyfile_state_free(state);
        match err {
            Some(e) if e.raw_os_error() == Some(libc::ECANCELED) => {
                Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
            }
            Some(e) => Err(e),
            None => Ok(ctx.reported),
        }
    }
}

/// Copy a folder's own metadata (mode, flags, extended attributes, ACLs)
/// onto an existing folder, then its access and modification dates.
pub fn copy_dir_metadata(from: &Path, to: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    let (f, t) = (c_path(from)?, c_path(to)?);
    // SAFETY: valid paths, no state.
    let rc = unsafe {
        libc::copyfile(
            f.as_ptr(),
            t.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA | libc::COPYFILE_NOFOLLOW,
        )
    };
    check(rc)?;
    set_times(to, meta)
}

/// Set the access and modification dates of `path` (not following a
/// symlink) to those in `meta`.
pub fn set_times(path: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    let p = c_path(path)?;
    let times = [
        libc::timespec {
            tv_sec: meta.atime(),
            tv_nsec: meta.atime_nsec(),
        },
        libc::timespec {
            tv_sec: meta.mtime(),
            tv_nsec: meta.mtime_nsec(),
        },
    ];
    // SAFETY: valid path and a two-element timespec array.
    check(unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            p.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })
}

/// fsync a file or folder.
pub fn fsync(path: &Path) -> io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

/// Remove `path`, which is not a folder (a file or a symlink, which is
/// not followed).
pub fn remove_entry(path: &Path, _meta: &std::fs::Metadata) -> io::Result<()> {
    std::fs::remove_file(path)
}

/// Nothing to do: Finder keeps no record next to a trashed item that
/// would outlive it.
pub fn forget_trash_record(_in_trash: &Path) {}

/// The words for a locked item in failure texts.
pub const LOCKED_REASON: &str = "it is locked";

/// True if another app holding the item open refused the operation.
/// macOS never refuses for that reason.
pub fn in_use_elsewhere(_err: &io::Error) -> bool {
    false
}

/// A full barrier on `dir`: `F_FULLFSYNC` (data really on the medium),
/// falling back to fsync where the volume doesn't support it.
pub fn full_fsync(dir: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open(dir)?;
    // SAFETY: a valid open descriptor.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) };
    if rc == 0 {
        Ok(())
    } else {
        file.sync_all()
    }
}

/// True if a process with this id is running.
pub fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// True if `meta` says the item is locked (Finder's Get Info → Locked,
/// the `uchg` flag): it can't be changed, renamed, moved or deleted.
pub fn locked_meta(meta: &std::fs::Metadata) -> bool {
    std::os::macos::fs::MetadataExt::st_flags(meta) & libc::UF_IMMUTABLE != 0
}

/// Lock `path` the way Finder's Get Info → Locked does (set `uchg`).
pub fn lock(path: &Path) -> io::Result<()> {
    let flags = std::os::macos::fs::MetadataExt::st_flags(&std::fs::symlink_metadata(path)?);
    let p = c_path(path)?;
    // SAFETY: `p` is a valid NUL-terminated path.
    check(unsafe { libc::lchflags(p.as_ptr(), flags | libc::UF_IMMUTABLE) })
}

/// Unlock `path` (clear `uchg`), leaving its other flags as they are.
pub fn unlock(path: &Path) -> io::Result<()> {
    let flags = std::os::macos::fs::MetadataExt::st_flags(&std::fs::symlink_metadata(path)?);
    let p = c_path(path)?;
    // SAFETY: `p` is a valid NUL-terminated path.
    check(unsafe { libc::lchflags(p.as_ptr(), flags & !libc::UF_IMMUTABLE) })
}

/// True if the volume of `folder` tells names apart by case
/// (`pathconf(_PC_CASE_SENSITIVE)`). False when it can't be asked.
pub fn case_sensitive(folder: &Path) -> bool {
    let Ok(path) = c_path(folder) else {
        return false;
    };
    // SAFETY: `path` is a valid NUL-terminated path.
    unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) == 1 }
}

/// True if macOS privacy protection (TCC) refused access: the system says
/// `EPERM` there, where missing permissions say `EACCES`.
pub fn blocked_by_privacy(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::EPERM)
}

/// The device of the volume that holds `path`.
pub fn device_of(path: &Path) -> io::Result<u64> {
    Ok(std::fs::metadata(path)?.dev())
}

/// The device of the volume that holds the item at `path` itself (a link
/// is not followed).
pub fn item_device(path: &Path) -> io::Result<u64> {
    Ok(std::fs::symlink_metadata(path)?.dev())
}

/// The identity of the item `meta` describes (device and inode). `path`
/// is not needed on macOS; Windows reads the identity through it.
pub fn identity_of(_path: &Path, meta: &std::fs::Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

/// Seconds and nanoseconds of the last status change (`ctime`).
pub fn changed_stamp(meta: &std::fs::Metadata) -> (i64, i64) {
    (meta.ctime(), meta.ctime_nsec())
}

/// Seconds and nanoseconds of the last modification.
pub fn modified_stamp(meta: &std::fs::Metadata) -> (i64, i64) {
    (meta.mtime(), meta.mtime_nsec())
}

/// Give the owner full access to folder `path` so its children can be
/// removed (a read-only folder keeps them otherwise).
pub fn allow_removing_children(path: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    if meta.permissions().mode() & 0o700 != 0o700 {
        let mode = meta.permissions().mode() | 0o700;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Create folder `path`, writable only by its owner while the copy fills
/// it (the real mode comes with the folder's metadata afterwards).
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

/// Make folder `dir` readable and writable by its owner only (0o700).
pub fn make_private(dir: &Path) -> io::Result<()> {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Create a symbolic link at `link` that points to `target`.
pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::sys::remove_tree;
    use std::fs;

    #[test]
    fn read_only_folders_can_be_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let ro = dir.path().join("ro");
        let other = dir.path().join("sub");
        fs::create_dir(&ro).unwrap();
        fs::create_dir(&other).unwrap();
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
        let to = other.join("ro");
        rename_excl_any(&ro, &to).unwrap();
        let mode = fs::metadata(&to).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o555);
        fs::set_permissions(&to, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn copies_keep_the_mode() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        fs::write(&src, "x").unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).unwrap();
        let dst = dir.path().join("dst.bin");
        copy_file(&src, &dst, &mut |_| true).unwrap();
        assert_eq!(
            fs::metadata(&dst).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn remove_tree_handles_read_only_folders() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir_all(top.join("inner")).unwrap();
        fs::write(top.join("inner/f"), "x").unwrap();
        fs::set_permissions(top.join("inner"), fs::Permissions::from_mode(0o500)).unwrap();
        remove_tree(&top).unwrap();
        assert!(!top.exists());
    }

    #[test]
    fn nul_bytes_are_rejected() {
        let bad = Path::new(std::ffi::OsStr::from_bytes(b"a\0b"));
        assert!(c_path(bad).is_err());
    }

    #[test]
    fn a_locked_folder_keeps_everything_in_it() {
        use crate::ops::sys::{remove_tree_except_locked, remove_tree_unlocking};
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir_all(top.join("locked dir")).unwrap();
        fs::write(top.join("locked dir/inside"), "x").unwrap();
        lock(&top.join("locked dir")).unwrap();
        let mut locked = Vec::new();
        remove_tree_except_locked(&top, &mut locked).unwrap();
        assert_eq!(locked, vec![top.join("locked dir")]);
        assert!(top.join("locked dir/inside").exists());
        remove_tree_unlocking(&top).unwrap();
        assert!(!top.exists());
    }
}
