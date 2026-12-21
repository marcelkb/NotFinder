//! Windows primitives for the file engine: exclusive rename
//! (`MoveFileExW` without replace), `CopyFileExW` with progress and
//! cancellation, flushing, dates, the read-only attribute and identity.
//!
//! Everything here blocks; call it from a background thread.

use std::ffi::c_void;
use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_LOCK_VIOLATION, ERROR_REQUEST_ABORTED, ERROR_SHARING_VIOLATION, STILL_ACTIVE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CopyFileExW, FileCaseSensitiveInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    MoveFileExW, SetFileAttributesW, BY_HANDLE_FILE_INFORMATION, COPY_FILE_COPY_SYMLINK,
    COPY_FILE_FAIL_IF_EXISTS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_CASE_SENSITIVE_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, PROGRESS_CANCEL, PROGRESS_CONTINUE,
};
use windows_sys::Win32::System::SystemServices::FILE_CS_FLAG_CASE_SENSITIVE_DIR;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::{unix_stamp, wide_path};

/// Open `path` itself (a folder, or a link without following it) only to
/// ask about it or to change its dates: no data access, shared with
/// everyone, so an app holding the file open doesn't refuse it.
fn open_item(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn check(ok: i32) -> io::Result<()> {
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Rename `from` to `to`, failing with `AlreadyExists` instead of
/// replacing anything. `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`
/// never replaces (`std::fs::rename` would). Across drives it fails with
/// `CrossesDevices`, so callers copy and delete as on macOS.
pub fn rename_excl(from: &Path, to: &Path) -> io::Result<()> {
    if to.starts_with(from) && to != from {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a folder can't be moved into itself",
        ));
    }
    let (f, t) = (wide_path(from), wide_path(to));
    // SAFETY: both arguments are valid NUL-terminated wide strings.
    check(unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), 0) })
}

/// [`rename_excl`]: Windows renames read-only folders without help.
pub fn rename_excl_any(from: &Path, to: &Path) -> io::Result<()> {
    rename_excl(from, to)
}

/// Cloning (ReFS block cloning) is not used: always "unsupported", so
/// callers copy.
pub fn clone(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// True for errors that mean "cloning isn't possible here, copy instead".
pub fn clone_unsupported(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::Unsupported
}

struct CallbackContext<'a> {
    on_bytes: &'a mut dyn FnMut(u64) -> bool,
    reported: u64,
}

unsafe extern "system" fn copy_progress(
    _total_size: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    _stream_number: u32,
    _reason: u32,
    _source: windows_sys::Win32::Foundation::HANDLE,
    _destination: windows_sys::Win32::Foundation::HANDLE,
    data: *const c_void,
) -> u32 {
    if data.is_null() {
        return PROGRESS_CONTINUE;
    }
    // SAFETY: `data` is the `CallbackContext` passed by `copy_file`, alive
    // for the whole `CopyFileExW` call, which calls back on its own thread.
    let ctx = unsafe { &mut *(data as *mut CallbackContext) };
    let transferred = transferred.max(0) as u64;
    let delta = transferred.saturating_sub(ctx.reported);
    ctx.reported = transferred;
    if (ctx.on_bytes)(delta) {
        PROGRESS_CONTINUE
    } else {
        PROGRESS_CANCEL
    }
}

/// Copy one file or symlink (not followed) to `to`, which must not exist,
/// with its attributes, alternate data streams and modification date.
/// `on_bytes` receives copied byte deltas and returns `false` to cancel
/// (the error is then `Interrupted`; Windows removes the partial copy).
/// Returns how many bytes were reported through `on_bytes`.
pub fn copy_file(from: &Path, to: &Path, on_bytes: &mut dyn FnMut(u64) -> bool) -> io::Result<u64> {
    let (f, t) = (wide_path(from), wide_path(to));
    let mut ctx = CallbackContext {
        on_bytes,
        reported: 0,
    };
    // SAFETY: valid wide strings; the callback and its context stay valid
    // for the duration of the call.
    let ok = unsafe {
        CopyFileExW(
            f.as_ptr(),
            t.as_ptr(),
            Some(copy_progress),
            &mut ctx as *mut CallbackContext as *const c_void,
            std::ptr::null_mut(),
            COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_COPY_SYMLINK,
        )
    };
    if ok != 0 {
        return Ok(ctx.reported);
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(ERROR_REQUEST_ABORTED as i32) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    Err(err)
}

/// Copy a folder's own attributes (hidden, system, read-only) onto an
/// existing folder, then its dates.
pub fn copy_dir_metadata(_from: &Path, to: &Path, meta: &Metadata) -> io::Result<()> {
    let attributes = meta.file_attributes() & !FILE_ATTRIBUTE_DIRECTORY;
    let attributes = if attributes == 0 {
        FILE_ATTRIBUTE_NORMAL
    } else {
        attributes
    };
    let t = wide_path(to);
    // SAFETY: a valid NUL-terminated wide string.
    check(unsafe { SetFileAttributesW(t.as_ptr(), attributes) })?;
    set_times(to, meta)
}

/// Set the creation, access and modification dates of `path` (not
/// following a link) to those in `meta`.
pub fn set_times(path: &Path, meta: &Metadata) -> io::Result<()> {
    let mut times = FileTimes::new()
        .set_accessed(meta.accessed()?)
        .set_modified(meta.modified()?);
    if let Ok(created) = meta.created() {
        times = times.set_created(created);
    }
    open_item(path, FILE_WRITE_ATTRIBUTES)?.set_times(times)
}

/// fsync a file (`FlushFileBuffers`). Folders can't be flushed on
/// Windows; NTFS journals their entries itself. A read-only file loses the
/// attribute for the flush only (flushing needs write access).
pub fn fsync(path: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() || meta.file_type().is_symlink() {
        return Ok(());
    }
    let read_only = meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0;
    if read_only {
        unlock(path)?;
    }
    let result = OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all());
    if read_only {
        lock(path)?;
    }
    result
}

/// [`fsync`]: Windows has no stronger barrier than `FlushFileBuffers`.
pub fn full_fsync(dir: &Path) -> io::Result<()> {
    fsync(dir)
}

/// Remove `path`, which is not a folder: a file, or a link (not followed).
/// A link to a folder or a junction is removed as a folder.
pub fn remove_entry(path: &Path, meta: &Metadata) -> io::Result<()> {
    if meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// After `in_trash` (a `$R…` item in a `$Recycle.Bin` folder) was put
/// back, remove its `$I…` record, or Explorer's Recycle Bin keeps
/// showing an entry that is no longer there. Other paths are left alone.
pub fn forget_trash_record(in_trash: &Path) {
    let (Some(name), Some(folder)) = (in_trash.file_name(), in_trash.parent()) else {
        return;
    };
    let in_bin = folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|bin| bin.eq_ignore_ascii_case("$Recycle.Bin"));
    let Some(suffix) = name.to_str().and_then(|n| n.strip_prefix("$R")) else {
        return;
    };
    if !in_bin {
        return;
    }
    let record = folder.join(format!("$I{suffix}"));
    match std::fs::remove_file(&record) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("can't remove {}: {e}", record.display()),
    }
}

/// The words for a read-only item in failure texts.
pub const LOCKED_REASON: &str = "it is read-only";

/// True if another app holding the item open refused the operation.
pub fn in_use_elsewhere(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(code) if code == ERROR_SHARING_VIOLATION as i32 || code == ERROR_LOCK_VIOLATION as i32
    )
}

/// True if a process with this id is running.
pub fn pid_alive(pid: u32) -> bool {
    // SAFETY: OpenProcess has no preconditions; the handle is closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // Access denied means it exists but belongs to someone else.
        return io::Error::last_os_error().kind() == io::ErrorKind::PermissionDenied;
    }
    let mut code = 0u32;
    // SAFETY: a valid process handle and a valid out-parameter.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: the handle came from OpenProcess.
    unsafe { CloseHandle(handle) };
    ok != 0 && code == STILL_ACTIVE as u32
}

/// True if `meta` says the item is locked: a file with the read-only
/// attribute, which Windows refuses to delete. Folders don't count:
/// Explorer sets the attribute on customised folders and ignores it.
pub fn locked_meta(meta: &Metadata) -> bool {
    !meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0
}

/// Set the read-only attribute of `path`.
pub fn lock(path: &Path) -> io::Result<()> {
    set_read_only(path, true)
}

/// Clear the read-only attribute of `path`, leaving its other attributes.
pub fn unlock(path: &Path) -> io::Result<()> {
    set_read_only(path, false)
}

fn set_read_only(path: &Path, on: bool) -> io::Result<()> {
    let attributes = std::fs::symlink_metadata(path)?.file_attributes();
    let attributes = if on {
        attributes | FILE_ATTRIBUTE_READONLY
    } else {
        attributes & !FILE_ATTRIBUTE_READONLY
    };
    let attributes = if attributes == 0 {
        FILE_ATTRIBUTE_NORMAL
    } else {
        attributes
    };
    let p = wide_path(path);
    // SAFETY: a valid NUL-terminated wide string.
    check(unsafe { SetFileAttributesW(p.as_ptr(), attributes) })
}

/// True if `folder` tells names apart by case (NTFS can, per folder,
/// `fsutil file setCaseSensitiveInfo`). False when it can't be asked.
pub fn case_sensitive(folder: &Path) -> bool {
    let Ok(dir) = open_item(folder, 0) else {
        return false;
    };
    let mut info = FILE_CASE_SENSITIVE_INFO { Flags: 0 };
    // SAFETY: a valid handle and a buffer of the size given.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            dir.as_raw_handle(),
            FileCaseSensitiveInfo,
            &mut info as *mut FILE_CASE_SENSITIVE_INFO as *mut c_void,
            std::mem::size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    };
    ok != 0 && info.Flags & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0
}

/// Windows has no privacy protection that refuses folders the way macOS
/// does.
pub fn blocked_by_privacy(_err: &io::Error) -> bool {
    false
}

/// The volume (serial number) that holds `path`.
pub fn device_of(path: &Path) -> io::Result<u64> {
    Ok(handle_identity(path)?.0)
}

/// The volume of the item at `path` itself: `device_of` already opens a
/// link rather than its target.
pub fn item_device(path: &Path) -> io::Result<u64> {
    device_of(path)
}

/// The identity of the item at `path`: volume serial number and file
/// index. When the item can't be opened, the path stands in for the index
/// so two different items never look the same.
pub fn identity_of(path: &Path, _meta: &Metadata) -> (u64, u64) {
    handle_identity(path).unwrap_or_else(|_| {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut hasher);
        (0, hasher.finish())
    })
}

fn handle_identity(path: &Path) -> io::Result<(u64, u64)> {
    let links = hard_links(path)?;
    Ok((u64::from(links.volume), links.index))
}

/// Which file an item is, and how many names it has.
pub(super) struct HardLinks {
    /// Serial number of the volume.
    pub volume: u32,
    /// The file's index on that volume.
    pub index: u64,
    /// Number of names (hard links) of the file.
    pub count: u32,
}

/// Read the [`HardLinks`] of the item at `path` (a link itself, not its
/// target). Opens the item without reading its contents.
pub(super) fn hard_links(path: &Path) -> io::Result<HardLinks> {
    let file = open_item(path, 0)?;
    // SAFETY: zeroed is a valid value for this plain C struct.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid handle and a valid out-parameter.
    check(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) })?;
    Ok(HardLinks {
        volume: info.dwVolumeSerialNumber,
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        count: info.nNumberOfLinks,
    })
}

/// The last change, as far as Windows reports one through `std`: the
/// last write.
pub fn changed_stamp(meta: &Metadata) -> (i64, i64) {
    unix_stamp(meta.last_write_time())
}

/// Seconds and nanoseconds of the last modification.
pub fn modified_stamp(meta: &Metadata) -> (i64, i64) {
    unix_stamp(meta.last_write_time())
}

/// Let the children of folder `path` be removed: a folder with the
/// read-only attribute can't be removed itself, so it loses it.
pub fn allow_removing_children(path: &Path, meta: &Metadata) -> io::Result<()> {
    if meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0 {
        set_read_only(path, false)?;
    }
    Ok(())
}

/// Create folder `path` (its attributes come afterwards, with
/// [`copy_dir_metadata`]).
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir(path)
}

/// Nothing to do: folders in the user's profile and temporary folder
/// already belong to the user alone.
pub fn make_private(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// Create a symbolic link at `link` that points to `target`: a folder
/// link when the target is a folder (Windows tells them apart).
pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    let resolved = match link.parent() {
        Some(parent) if target.is_relative() => parent.join(target),
        _ => target.to_path_buf(),
    };
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}
