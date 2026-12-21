//! The Trash (spec 40 F33): which folders it consists of, whether an item
//! already lies in it, and what it holds.
//!
//! The system keeps one Trash per place (per drive, and on macOS one for
//! iCloud Drive); NotFinder shows them as one, like Finder and Explorer.
//! Where they are is in `crate::sys`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::dir_size::{dir_size, DirSize, DEFAULT_WALK_CAP};
use crate::entry::Entry;
use crate::listing::{list_dir, ListError};

/// How the Trash is called everywhere in the app.
pub const TRASH_LABEL: &str = "Trash";

pub use crate::sys::{current_folders, is_trash_folder};

/// Whether `path` lies in the Trash (at any depth). The Trash folders
/// themselves don't. Decided from the path alone.
pub fn is_in_trash(path: &Path, home: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|folder| is_trash_folder(folder, home))
}

/// The items in `folders` as one list. The first folder is the startup
/// disk's Trash: when macOS blocks it, that is the answer. A folder that
/// doesn't exist is an empty one; another drive's Trash that can't be read
/// is left out and logged.
///
/// Items whose names start with a dot count as visible: the list shows
/// everything Empty Trash deletes, except the system's own bookkeeping
/// files (Finder's `.DS_Store`).
///
/// Blocks: call it off the UI thread.
pub fn list(folders: &[PathBuf]) -> Result<Vec<Entry>, ListError> {
    let mut all = Vec::new();
    for (i, folder) in folders.iter().enumerate() {
        match list_dir(folder) {
            Ok(entries) => all.extend(entries),
            Err(ListError::NotFound) => {}
            Err(error) if i == 0 => return Err(error),
            Err(error) => log::warn!("can't read the Trash {}: {error:?}", folder.display()),
        }
    }
    crate::sys::tidy_trash_entries(&mut all);
    for entry in &mut all {
        entry.is_hidden = false;
    }
    Ok(all)
}

/// The total size of `items`, folders with everything in them. `None` when
/// cancelled or when there is too much to count.
///
/// Blocks: call it off the UI thread.
pub fn total_size(items: &[Entry], cancel: &AtomicBool) -> Option<u64> {
    let mut total = 0u64;
    for item in items {
        total += match item.size {
            Some(size) => size,
            // A link to a folder is not the folder.
            None if item.is_symlink => 0,
            None => match dir_size(&item.path, DEFAULT_WALK_CAP, cancel) {
                Ok(DirSize::Exact { bytes, .. }) => bytes,
                Ok(DirSize::TooLarge | DirSize::Cancelled) => return None,
                Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
                Err(_) => return None,
            },
        };
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_list_joins_the_folders_and_shows_hidden_items() {
        let dir = tempfile::tempdir().unwrap();
        let (home, drive) = (dir.path().join("home"), dir.path().join("usb"));
        fs::create_dir_all(home.join("Old")).unwrap();
        fs::create_dir_all(&drive).unwrap();
        fs::write(home.join("Old/a.bin"), vec![0; 1000]).unwrap();
        fs::write(home.join(".env"), "secret").unwrap();
        fs::write(drive.join("b.txt"), "four").unwrap();
        let items = list(&[home, dir.path().join("missing"), drive]).unwrap();
        let mut names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        names.sort();
        assert_eq!(names, [".env", "Old", "b.txt"]);
        assert!(items.iter().all(|e| !e.is_hidden));

        let total = total_size(&items, &AtomicBool::new(false)).unwrap();
        assert!(total >= 1010, "{total}");
        assert_eq!(total_size(&items, &AtomicBool::new(true)), None);
    }

    #[test]
    // Unix permission bits: Windows has no such mode.
    #[cfg(unix)]
    fn only_the_first_folder_decides_about_errors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (open, locked) = (dir.path().join("open"), dir.path().join("locked"));
        fs::create_dir_all(&open).unwrap();
        fs::create_dir_all(&locked).unwrap();
        fs::write(open.join("a.txt"), "a").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let blocked = list(&[locked.clone(), open.clone()]);
        let rest = list(&[open, locked.clone()]);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(blocked.unwrap_err(), ListError::PermissionDenied);
        assert_eq!(rest.unwrap().len(), 1);
        // No Trash yet: nothing was ever deleted.
        assert!(list(&[dir.path().join("missing")]).unwrap().is_empty());
    }
}
