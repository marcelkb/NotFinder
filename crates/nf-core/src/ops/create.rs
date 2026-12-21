//! New Folder / New File, symlinks, and Delete Immediately (spec 20), and
//! why a creation failed (spec 40 F03).
//!
//! Creation is exclusive: a name taken in the meantime makes the attempt
//! fail and the next number is tried, so nothing is ever overwritten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::naming;
use super::sys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewKind {
    Folder,
    File,
}

impl NewKind {
    pub fn base_name(self) -> &'static str {
        match self {
            NewKind::Folder => "untitled folder",
            NewKind::File => "untitled file",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            NewKind::Folder => "folder",
            NewKind::File => "file",
        }
    }
}

/// Create "untitled folder" / "untitled file" (then " 2", " 3", …) in
/// `dir`. Returns the new item's path.
pub fn create_new(dir: &Path, kind: NewKind) -> io::Result<PathBuf> {
    first_free(naming::whole_candidates(kind.base_name()), |name| {
        let path = dir.join(name);
        match kind {
            NewKind::Folder => fs::create_dir(&path),
            NewKind::File => fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map(drop),
        }
        .map(|()| path)
    })
}

/// Try `attempt` with each name until one isn't taken.
pub fn first_free<T>(
    names: impl Iterator<Item = String>,
    mut attempt: impl FnMut(&str) -> io::Result<T>,
) -> io::Result<T> {
    for name in names {
        match attempt(&name) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            other => return other,
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Facts about the folder a creation failed in, for [`explain_failure`].
pub struct FolderFacts<'a> {
    /// The folder's display name: its last path component, or the boot
    /// volume's name at `/`.
    pub display_name: &'a str,
    /// The folder is the root of the boot disk (`/`).
    pub is_boot_root: bool,
    /// The folder's file system is mounted read-only.
    pub read_only_volume: bool,
}

/// Why New Folder / New File failed (spec 40 F03): what, where and why.
pub fn explain_failure(kind: NewKind, folder: &FolderFacts, err: &io::Error) -> String {
    let read_only = err.kind() == io::ErrorKind::ReadOnlyFilesystem || folder.read_only_volume;
    let why = if read_only && folder.is_boot_root {
        "macOS keeps the top level of the system disk read-only".to_string()
    } else if read_only {
        "the disk is read-only".to_string()
    } else if err.kind() == io::ErrorKind::PermissionDenied {
        "you don't have permission to write there".to_string()
    } else {
        let text = err.to_string();
        text.split(" (os error").next().unwrap_or(&text).to_string()
    };
    format!(
        "Couldn't create a new {} in “{}”: {why}.",
        kind.noun(),
        folder.display_name
    )
}

/// Facts for [`explain_failure`] read from the file system.
pub fn folder_facts<'a>(dir: &Path, display_name: &'a str) -> FolderFacts<'a> {
    let space = crate::space::space_info(dir).ok();
    FolderFacts {
        display_name,
        is_boot_root: dir == Path::new("/"),
        read_only_volume: space.is_some_and(|s| s.read_only),
    }
}

/// Create a symbolic link to `target` (its absolute path) in `dir` under
/// the first free name of `names`.
pub fn symlink_to(
    target: &Path,
    dir: &Path,
    names: impl Iterator<Item = String>,
) -> io::Result<PathBuf> {
    let absolute = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::env::current_dir()?.join(target)
    };
    first_free(names, |name| {
        let path = dir.join(name);
        sys::symlink(&absolute, &path).map(|()| path)
    })
}

/// A symlink beside `target` named "<name> symlink" (numbered if taken).
pub fn symlink_beside(target: &Path) -> io::Result<PathBuf> {
    let dir = target
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent folder"))?;
    let name = crate::entry::display_name(target);
    symlink_to(target, dir, naming::suffixed_candidates(&name, "symlink"))
}

/// A symlink in `dir` keeping the target's name (numbered if taken).
pub fn symlink_into(target: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = crate::entry::display_name(target);
    let is_dir = target.is_dir();
    symlink_to(target, dir, naming::candidates(&name, is_dir))
}

/// Delete `path` permanently (folders recursively, symlinks not
/// followed), except locked items: they and the folders holding them
/// stay, and their paths are added to `locked`. Not undoable.
pub fn delete_permanently(path: &Path, locked: &mut Vec<PathBuf>) -> io::Result<()> {
    sys::remove_tree_except_locked(path, locked)?;
    forget_if_gone(path);
    Ok(())
}

/// [`delete_permanently`] including locked items, for when the user
/// agreed to delete them anyway.
pub fn delete_permanently_unlocking(path: &Path) -> io::Result<()> {
    sys::remove_tree_unlocking(path)?;
    forget_if_gone(path);
    Ok(())
}

/// An item deleted from the Recycle Bin takes its record along, or
/// Explorer keeps listing it (a no-op elsewhere). Locked items inside can
/// keep it from going entirely.
fn forget_if_gone(path: &Path) {
    if !sys::exists(path) {
        sys::forget_trash_record(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_items_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let a = create_new(dir.path(), NewKind::Folder).unwrap();
        let b = create_new(dir.path(), NewKind::Folder).unwrap();
        let f = create_new(dir.path(), NewKind::File).unwrap();
        assert_eq!(a.file_name().unwrap(), "untitled folder");
        assert_eq!(b.file_name().unwrap(), "untitled folder 2");
        assert_eq!(f.file_name().unwrap(), "untitled file");
        assert_eq!(fs::read(&f).unwrap().len(), 0);
    }

    #[test]
    // Only macOS keeps the top of the system disk read-only.
    #[cfg(target_os = "macos")]
    fn creating_at_the_disk_root_explains_why() {
        let err = create_new(Path::new("/"), NewKind::Folder).unwrap_err();
        let facts = folder_facts(Path::new("/"), "Macintosh HD");
        assert_eq!(
            explain_failure(NewKind::Folder, &facts, &err),
            "Couldn't create a new folder in “Macintosh HD”: macOS keeps the top level of the system disk read-only."
        );
    }

    #[test]
    fn synthetic_errors_map() {
        let stick = FolderFacts {
            display_name: "STICK",
            is_boot_root: false,
            read_only_volume: false,
        };
        let rofs = io::Error::from(io::ErrorKind::ReadOnlyFilesystem);
        assert_eq!(
            explain_failure(NewKind::File, &stick, &rofs),
            "Couldn't create a new file in “STICK”: the disk is read-only."
        );
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(explain_failure(NewKind::Folder, &stick, &denied)
            .ends_with("you don't have permission to write there."));
        let other = io::Error::other("No space left on device");
        assert!(
            explain_failure(NewKind::Folder, &stick, &other).ends_with("No space left on device.")
        );
    }

    #[test]
    fn symlinks_point_to_absolute_paths() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("doc.txt");
        fs::write(&target, "x").unwrap();
        let a = symlink_beside(&target).unwrap();
        let b = symlink_beside(&target).unwrap();
        assert_eq!(a.file_name().unwrap(), "doc.txt symlink");
        assert_eq!(b.file_name().unwrap(), "doc.txt symlink 2");
        assert_eq!(fs::read_link(&a).unwrap(), target);
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let c = symlink_into(&target, &other).unwrap();
        assert_eq!(c.file_name().unwrap(), "doc.txt");
        let d = symlink_into(&target, &other).unwrap();
        assert_eq!(d.file_name().unwrap(), "doc 2.txt");
    }
}
