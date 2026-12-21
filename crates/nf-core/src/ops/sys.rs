//! The file engine's view of the file system: errors in words, the
//! delete walker, and the item identity used to notice changes. The
//! platform primitives (rename, copy, flags, …) come from `crate::sys` and
//! are re-exported here, so callers use `ops::sys::…` on every platform.
//!
//! Everything here blocks; call it from a background thread.

use std::io;
use std::path::{Path, PathBuf};

pub use crate::sys::*;

/// Whether `item` (a link itself, not its target) is on the same volume as
/// `folder`. False when either can't be read.
pub fn same_volume(item: &Path, folder: &Path) -> bool {
    match (item_device(item), device_of(folder)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// True if `path` exists (without following a final symlink).
pub fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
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
    /// Refuse it with `PermissionDenied`.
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
    if locked_meta(&meta) {
        match locked {
            LockedItems::Keep(list) => {
                list.push(path.to_path_buf());
                return Ok(());
            }
            LockedItems::Unlock => unlock(path)?,
            // Windows deletes a read-only file when asked (std ignores
            // the attribute), so the lock is honoured here, not by the OS.
            LockedItems::Fail => return Err(io::ErrorKind::PermissionDenied.into()),
        }
    }
    if !meta.is_dir() {
        return remove_entry(path, &meta);
    }
    allow_removing_children(path, &meta)?;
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

/// True if `path` is locked (Finder's Get Info → Locked on macOS, the
/// read-only attribute on Windows): it can't be deleted until unlocked.
pub fn is_locked(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| locked_meta(&meta))
}

/// [`reason`] for a failure on `path`: names the lock when that is what
/// refused it.
pub fn reason_at(err: &io::Error, path: &Path) -> String {
    if err.kind() == io::ErrorKind::PermissionDenied && is_locked(path) {
        LOCKED_REASON.into()
    } else {
        reason(err)
    }
}

/// The identity of an item: device and inode (volume serial number and
/// file index on Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
}

impl Identity {
    pub fn of(path: &Path) -> io::Result<Identity> {
        Ok(Identity::read(path, &std::fs::symlink_metadata(path)?))
    }

    /// The identity of `path`, whose metadata `meta` was just read.
    pub fn read(path: &Path, meta: &std::fs::Metadata) -> Identity {
        let (dev, ino) = identity_of(path, meta);
        Identity { dev, ino }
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
    pub file_type: std::fs::FileType,
}

impl Snapshot {
    /// The snapshot of `path`, whose metadata `meta` was just read.
    pub fn read(path: &Path, meta: &std::fs::Metadata) -> Snapshot {
        Snapshot {
            identity: Identity::read(path, meta),
            size: meta.len(),
            mtime: modified_stamp(meta),
            ctime: changed_stamp(meta),
            file_type: meta.file_type(),
        }
    }

    pub fn of(path: &Path) -> io::Result<Snapshot> {
        Ok(Snapshot::read(path, &std::fs::symlink_metadata(path)?))
    }
}

/// A short reason for an error, as used in messages ("permission denied").
pub fn reason(err: &io::Error) -> String {
    use io::ErrorKind as K;
    if in_use_elsewhere(err) {
        return "it is open in another app".into();
    }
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

    #[test]
    fn items_in_a_folder_are_on_its_volume() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, "a").unwrap();
        assert!(same_volume(&file, dir.path()));
        assert!(!same_volume(&dir.path().join("missing"), dir.path()));
    }

    #[test]
    fn locked_items_are_seen_and_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        assert!(!is_locked(&file));
        lock(&file).unwrap();
        assert!(is_locked(&file));
        assert!(remove_tree(&file).is_err());
        assert!(file.exists());
        unlock(&file).unwrap();
        assert!(!is_locked(&file));
        remove_tree(&file).unwrap();
    }

    #[test]
    fn failures_on_locked_items_say_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        lock(&file).unwrap();
        let err = remove_tree(&file).unwrap_err();
        assert_eq!(reason_at(&err, &file), LOCKED_REASON);
        unlock(&file).unwrap();
        assert_eq!(reason_at(&err, &file), reason(&err));
    }

    #[test]
    fn removing_a_tree_keeps_locked_items() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir_all(top.join("sub")).unwrap();
        fs::write(top.join("plain"), "x").unwrap();
        fs::write(top.join("sub/locked"), "x").unwrap();
        lock(&top.join("sub/locked")).unwrap();
        let mut locked = Vec::new();
        remove_tree_except_locked(&top, &mut locked).unwrap();
        assert_eq!(locked, vec![top.join("sub/locked")]);
        assert!(!top.join("plain").exists());
        assert!(top.join("sub/locked").exists());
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
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        rename_excl(&a, &dir.path().join("c")).unwrap();
        assert!(!a.exists());
    }

    #[test]
    fn copies_report_progress_and_never_replace() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        fs::write(&src, vec![7u8; 3_000_000]).unwrap();
        let dst = dir.path().join("dst.bin");
        let mut seen = 0u64;
        copy_file(&src, &dst, &mut |n| {
            seen += n;
            true
        })
        .unwrap();
        assert_eq!(fs::read(&dst).unwrap().len(), 3_000_000);
        let err = copy_file(&src, &dst, &mut |_| true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(seen <= 3_000_000);
    }

    #[test]
    fn reasons_read_well() {
        assert_eq!(
            reason(&io::ErrorKind::PermissionDenied.into()),
            "permission denied"
        );
        assert_eq!(
            reason(&io::ErrorKind::StorageFull.into()),
            "the disk is full"
        );
        assert_eq!(reason(&io::Error::other("Odd failure")), "odd failure");
    }

    // ===== Rename, copy, delete: the same on macOS and Windows =====

    fn set_read_only(path: &Path, on: bool) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(on);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[test]
    fn exclusive_rename_never_replaces_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::create_dir(&a).unwrap();
        fs::write(a.join("x"), "x").unwrap();
        fs::create_dir(&b).unwrap();
        let err = rename_excl(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(a.join("x").exists());
        assert_eq!(fs::read_dir(&b).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_never_moves_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::write(a.join("x"), "x").unwrap();
        assert!(rename_excl(&a, &a.join("sub/a")).is_err());
        assert!(a.join("x").exists());
        assert!(!a.join("sub/a").exists());
    }

    #[test]
    fn renaming_into_another_folder_takes_the_contents_along() {
        let dir = tempfile::tempdir().unwrap();
        let (a, other) = (dir.path().join("a"), dir.path().join("other"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::write(a.join("sub/x"), "x").unwrap();
        fs::create_dir(&other).unwrap();
        rename_excl(&a, &other.join("a2")).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(other.join("a2/sub/x")).unwrap(), "x");
    }

    #[test]
    fn removing_a_tree_never_follows_a_link_to_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (outside, top) = (dir.path().join("outside"), dir.path().join("top"));
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "keep").unwrap();
        fs::create_dir(&top).unwrap();
        symlink(&outside, &top.join("link")).unwrap();
        remove_tree(&top).unwrap();
        assert!(!top.exists());
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn removing_a_tree_stops_at_a_locked_file_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir(&top).unwrap();
        let file = top.join("locked");
        fs::write(&file, "x").unwrap();
        lock(&file).unwrap();
        let err = remove_tree(&top).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(reason_at(&err, &file), LOCKED_REASON);
        assert!(file.exists());
        unlock(&file).unwrap();
        remove_tree(&top).unwrap();
    }

    #[test]
    fn removing_a_tree_removes_read_only_folders() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir_all(top.join("ro")).unwrap();
        fs::write(top.join("ro/f"), "x").unwrap();
        set_read_only(&top.join("ro"), true);
        remove_tree(&top).unwrap();
        assert!(!top.exists());
    }

    #[test]
    fn copies_keep_the_modification_date() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        fs::write(&src, "x").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        fs::File::options()
            .write(true)
            .open(&src)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let dst = dir.path().join("dst.txt");
        copy_file(&src, &dst, &mut |_| true).unwrap();
        let stamp = |path: &Path| modified_stamp(&fs::symlink_metadata(path).unwrap()).0;
        assert_eq!(stamp(&dst), 1_500_000_000);
    }

    #[test]
    fn copies_of_a_link_are_links() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("target.txt"), "x").unwrap();
        let link = dir.path().join("link");
        symlink(Path::new("target.txt"), &link).unwrap();
        let copy = dir.path().join("copy");
        copy_file(&link, &copy, &mut |_| true).unwrap();
        assert!(fs::symlink_metadata(&copy)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_link(&copy).unwrap(), Path::new("target.txt"));
    }

    #[test]
    fn flushing_a_read_only_file_keeps_it_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        set_read_only(&file, true);
        fsync(&file).unwrap();
        assert!(fs::metadata(&file).unwrap().permissions().readonly());
        set_read_only(&file, false);
    }

    #[test]
    fn long_paths_can_be_renamed_copied_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        let deep = (0..6).fold(top.clone(), |path, i| {
            path.join(format!("{i}{}", "d".repeat(50)))
        });
        fs::create_dir_all(&deep).unwrap();
        assert!(deep.as_os_str().len() > 300);
        let file = deep.join("file.txt");
        fs::write(&file, "x").unwrap();
        let renamed = deep.join("renamed.txt");
        rename_excl(&file, &renamed).unwrap();
        copy_file(&renamed, &deep.join("copy.txt"), &mut |_| true).unwrap();
        assert_eq!(fs::read_to_string(deep.join("copy.txt")).unwrap(), "x");
        remove_tree(&top).unwrap();
        assert!(!top.exists());
    }
}
