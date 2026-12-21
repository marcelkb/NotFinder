//! Thin wrappers around the kernel primitives the engine relies on:
//! exclusive rename (`renamex_np` + `RENAME_EXCL`), `clonefile`,
//! `copyfile` with progress and cancellation, flushing, dates.
//!
//! Everything here blocks; call it from a background thread.

use std::ffi::{c_char, c_int, c_void, CString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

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

/// True if `path` exists (without following a final symlink).
pub fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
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
            if exists(to) {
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
    let file = std::fs::File::open(path)?;
    file.sync_all()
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

/// Remove `path` and everything in it, even folders that have become
/// read-only (they get owner permissions back first). Never follows
/// symlinks. Used to clean up staging items and for Delete Immediately.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    remove_tree_with(path, &mut LockedItems::Fail)
}

/// [`remove_tree`], except that locked items (Finder's Locked, the
/// `uchg` flag) and everything in a locked folder stay: their paths are
/// added to `locked`, and the folders that still hold them stay too.
pub fn remove_tree_except_locked(path: &Path, locked: &mut Vec<PathBuf>) -> io::Result<()> {
    remove_tree_with(path, &mut LockedItems::Keep(locked))
}

/// [`remove_tree`] that unlocks locked items first. Only for items the
/// user agreed to delete although they are locked.
pub fn remove_tree_unlocking(path: &Path) -> io::Result<()> {
    remove_tree_with(path, &mut LockedItems::Unlock)
}

/// What [`remove_tree_with`] does with a locked item.
enum LockedItems<'a> {
    /// Try to delete it anyway (and fail).
    Fail,
    Keep(&'a mut Vec<PathBuf>),
    Unlock,
}

impl LockedItems<'_> {
    fn kept(&self) -> usize {
        match self {
            LockedItems::Keep(list) => list.len(),
            LockedItems::Fail | LockedItems::Unlock => 0,
        }
    }
}

fn remove_tree_with(path: &Path, locked: &mut LockedItems) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if flags_lock(&meta) {
        match locked {
            LockedItems::Keep(list) => {
                list.push(path.to_path_buf());
                return Ok(());
            }
            LockedItems::Unlock => unlock(path)?,
            LockedItems::Fail => {}
        }
    }
    if !meta.is_dir() {
        return std::fs::remove_file(path);
    }
    if meta.permissions().mode() & 0o700 != 0o700 {
        let mode = meta.permissions().mode() | 0o700;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    let kept_before = locked.kept();
    let mut first_error = None;
    for child in std::fs::read_dir(path)? {
        let child = child?;
        if let Err(e) = remove_tree_with(&child.path(), locked) {
            first_error.get_or_insert(e);
        }
    }
    match first_error {
        Some(e) => Err(e),
        None if locked.kept() > kept_before => Ok(()),
        None => std::fs::remove_dir(path),
    }
}

fn flags_lock(meta: &std::fs::Metadata) -> bool {
    std::os::macos::fs::MetadataExt::st_flags(meta) & libc::UF_IMMUTABLE != 0
}

/// True if `path` is locked (Finder's Get Info → Locked, the `uchg` flag):
/// it can't be changed, renamed, moved or deleted until unlocked.
pub fn is_locked(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| flags_lock(&meta))
}

/// Unlock `path` (clear `uchg`), leaving its other flags as they are.
pub fn unlock(path: &Path) -> io::Result<()> {
    let flags = std::os::macos::fs::MetadataExt::st_flags(&std::fs::symlink_metadata(path)?);
    let p = c_path(path)?;
    // SAFETY: `p` is a valid NUL-terminated path.
    check(unsafe { libc::lchflags(p.as_ptr(), flags & !libc::UF_IMMUTABLE) })
}

/// [`reason`] for a failure on `path`: names the lock when that is what
/// refused it.
pub fn reason_at(err: &io::Error, path: &Path) -> String {
    if err.kind() == io::ErrorKind::PermissionDenied && is_locked(path) {
        "it is locked".into()
    } else {
        reason(err)
    }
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

/// The identity of an item: device and inode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
}

impl Identity {
    pub fn of(path: &Path) -> io::Result<Identity> {
        Ok(Identity::from_meta(&std::fs::symlink_metadata(path)?))
    }

    pub fn from_meta(meta: &std::fs::Metadata) -> Identity {
        Identity {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }
}

/// What a source looked like when it was read: enough to tell later
/// whether it changed (spec 20 cross-volume moves).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub identity: Identity,
    pub size: u64,
    pub mtime: (i64, i64),
    pub ctime: (i64, i64),
    pub file_type: u32,
}

impl Snapshot {
    pub fn from_meta(meta: &std::fs::Metadata) -> Snapshot {
        Snapshot {
            identity: Identity::from_meta(meta),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            file_type: meta.mode() & libc::S_IFMT as u32,
        }
    }

    pub fn of(path: &Path) -> io::Result<Snapshot> {
        Ok(Snapshot::from_meta(&std::fs::symlink_metadata(path)?))
    }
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

/// A short reason for an error, as used in messages ("permission denied").
pub fn reason(err: &io::Error) -> String {
    use io::ErrorKind as K;
    match err.kind() {
        K::PermissionDenied => "permission denied".into(),
        K::AlreadyExists => "an item with that name already exists".into(),
        K::NotFound => "it no longer exists".into(),
        K::StorageFull => "the disk is full".into(),
        K::ReadOnlyFilesystem => "the disk is read-only".into(),
        K::InvalidFilename => "the name is too long".into(),
        K::ResourceBusy => "it is in use".into(),
        K::Interrupted => "cancelled".into(),
        _ => {
            let text = err.to_string();
            // "Permission denied (os error 13)" → "Permission denied"
            let text = text.split(" (os error").next().unwrap_or(&text);
            let mut chars = text.chars();
            match chars.next() {
                Some(c) => c.to_lowercase().chain(chars).collect(),
                None => text.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A file locked the way Finder's Get Info → Locked does it.
    fn lock(path: &Path) {
        let p = c_path(path).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::lchflags(p.as_ptr(), libc::UF_IMMUTABLE) }, 0);
    }

    #[test]
    fn locked_items_are_seen_and_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        assert!(!is_locked(&file));
        lock(&file);
        assert!(is_locked(&file));
        assert!(fs::remove_file(&file).is_err());
        unlock(&file).unwrap();
        assert!(!is_locked(&file));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn failures_on_locked_items_say_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        lock(&file);
        let err = fs::remove_file(&file).unwrap_err();
        assert_eq!(reason_at(&err, &file), "it is locked");
        unlock(&file).unwrap();
        assert_eq!(reason_at(&err, &file), reason(&err));
    }

    #[test]
    fn removing_a_tree_keeps_locked_items() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir_all(top.join("sub")).unwrap();
        fs::create_dir_all(top.join("locked dir")).unwrap();
        fs::write(top.join("plain"), "x").unwrap();
        fs::write(top.join("sub/locked"), "x").unwrap();
        fs::write(top.join("locked dir/inside"), "x").unwrap();
        lock(&top.join("sub/locked"));
        lock(&top.join("locked dir"));
        let mut locked = Vec::new();
        remove_tree_except_locked(&top, &mut locked).unwrap();
        locked.sort();
        assert_eq!(locked, vec![top.join("locked dir"), top.join("sub/locked")]);
        assert!(!top.join("plain").exists());
        assert!(top.join("sub/locked").exists());
        assert!(top.join("locked dir/inside").exists());
        remove_tree_unlocking(&top).unwrap();
        assert!(!top.exists());
    }

    #[test]
    fn case_sensitivity_matches_the_volume() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "").unwrap();
        let finds_other_case = dir.path().join("A").exists();
        assert_eq!(case_sensitive(dir.path()), !finds_other_case);
        assert!(!case_sensitive(&dir.path().join("missing")));
    }

    #[test]
    fn exclusive_rename_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let err = rename_excl(&a, &b).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EEXIST));
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        rename_excl(&a, &dir.path().join("c")).unwrap();
        assert!(!a.exists());
    }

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
    fn copies_keep_metadata_and_report_progress() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        fs::write(&src, vec![7u8; 3_000_000]).unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).unwrap();
        let dst = dir.path().join("dst.bin");
        let mut seen = 0u64;
        copy_file(&src, &dst, &mut |n| {
            seen += n;
            true
        })
        .unwrap();
        assert_eq!(fs::read(&dst).unwrap().len(), 3_000_000);
        assert_eq!(
            fs::metadata(&dst).unwrap().permissions().mode() & 0o777,
            0o640
        );
        // Never over an existing file.
        let err = copy_file(&src, &dst, &mut |_| true).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EEXIST));
        assert!(seen <= 3_000_000);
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
        use std::os::unix::ffi::OsStrExt;
        let bad = Path::new(std::ffi::OsStr::from_bytes(b"a\0b"));
        assert!(c_path(bad).is_err());
    }

    #[test]
    fn reasons_read_well() {
        assert_eq!(
            reason(&io::Error::from_raw_os_error(libc::EACCES)),
            "permission denied"
        );
        assert_eq!(
            reason(&io::Error::from_raw_os_error(libc::ENOSPC)),
            "the disk is full"
        );
    }
}
