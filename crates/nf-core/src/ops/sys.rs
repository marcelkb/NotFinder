//! The file engine's view of the file system: errors in words, the
//! delete walker, and the item identity used to notice changes. The
//! platform primitives (rename, copy, flags, …) come from `crate::sys` and
//! are re-exported here, so callers use `ops::sys::…` on every platform.
//!
//! Everything here blocks; call it from a background thread.

use std::io;
use std::path::{Path, PathBuf};

pub use crate::sys::*;

/// True if `path` exists (without following a final symlink).
pub fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// fsync a file or folder.
pub fn fsync(path: &Path) -> io::Result<()> {
    let file = std::fs::File::open(path)?;
    file.sync_all()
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
    if locked_meta(&meta) {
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
        "it is locked".into()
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
    fn locked_items_are_seen_and_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        assert!(!is_locked(&file));
        lock(&file).unwrap();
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
        lock(&file).unwrap();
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
        lock(&top.join("sub/locked")).unwrap();
        lock(&top.join("locked dir")).unwrap();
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
}
