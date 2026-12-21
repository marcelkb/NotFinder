//! The Trash (spec 40 F33): which folders it consists of, whether an item
//! already lies in it, and what it holds.
//!
//! macOS keeps one Trash per place: `~/.Trash` for the startup disk, one
//! for iCloud Drive, and `.Trashes/<user id>` on every other drive. Finder
//! shows them as one; so does NotFinder. Reading `~/.Trash` needs Full Disk
//! Access.

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::dir_size::{dir_size, DirSize, DEFAULT_WALK_CAP};
use crate::entry::Entry;
use crate::listing::{list_dir, ListError};

/// How the Trash is called everywhere in the app.
pub const TRASH_LABEL: &str = "Trash";

/// The Trash folders inside the home folder: the startup disk's, then
/// iCloud Drive's (where it is depends on the macOS version).
const IN_HOME: [&str; 3] = [
    ".Trash",
    "Library/Mobile Documents/.Trash",
    "Library/Mobile Documents/com~apple~CloudDocs/.Trash",
];

/// The folder other drives keep their Trash in, one subfolder per user.
const ON_DRIVES: &str = ".Trashes";

/// Finder's own file in every folder it has shown; not something the user
/// put in the Trash.
const FINDER_FILE: &str = ".DS_Store";

/// Whether `path` is itself one of the folders the Trash consists of.
/// Decided from the path alone.
pub fn is_trash_folder(path: &Path, home: &Path) -> bool {
    if IN_HOME.iter().any(|sub| path == home.join(sub)) {
        return true;
    }
    // `/.Trashes/501` or `/Volumes/<name>/.Trashes/501`.
    let names: Vec<&OsStr> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let (trashes, user) = match names.as_slice() {
        [trashes, user] => (trashes, user),
        [volumes, _, trashes, user] if *volumes == "Volumes" => (trashes, user),
        _ => return false,
    };
    *trashes == ON_DRIVES
        && user
            .to_str()
            .is_some_and(|u| !u.is_empty() && u.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `path` lies in the Trash (at any depth). The Trash folders
/// themselves don't. Decided from the path alone.
pub fn is_in_trash(path: &Path, home: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|folder| is_trash_folder(folder, home))
}

/// Every folder the Trash of user `uid` may consist of, the startup disk's
/// first. `drives` are the mount points of the other local drives.
pub fn trash_folders(home: &Path, drives: &[PathBuf], uid: u32) -> Vec<PathBuf> {
    let on_drive = |drive: &Path| drive.join(ON_DRIVES).join(uid.to_string());
    IN_HOME
        .iter()
        .map(|sub| home.join(sub))
        .chain(std::iter::once(on_drive(Path::new("/"))))
        .chain(drives.iter().map(|d| on_drive(d)))
        .collect()
}

/// [`trash_folders`] for this user and the drives mounted now. Network
/// shares are left out: macOS has no Trash on them. Doesn't block on a
/// drive that stopped answering.
pub fn current_folders() -> Vec<PathBuf> {
    let uid = crate::sys::user_id();
    trash_folders(
        &crate::places::home_dir(),
        &crate::space::local_drives(),
        uid,
    )
}

/// The items in `folders` as one list. The first folder is the startup
/// disk's Trash: when macOS blocks it, that is the answer. A folder that
/// doesn't exist is an empty one; another drive's Trash that can't be read
/// is left out and logged.
///
/// Items whose names start with a dot count as visible: the list shows
/// everything Empty Trash deletes. Only Finder's `.DS_Store` is left out.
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
    all.retain(|entry| entry.name != FINDER_FILE);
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

    const HOME: &str = "/Users/ada";

    fn folder(path: &str) -> bool {
        is_trash_folder(Path::new(path), Path::new(HOME))
    }

    fn inside(path: &str) -> bool {
        is_in_trash(Path::new(path), Path::new(HOME))
    }

    #[test]
    fn trash_folders_are_recognised() {
        assert!(folder("/Users/ada/.Trash"));
        assert!(folder("/Users/ada/Library/Mobile Documents/.Trash"));
        assert!(folder(
            "/Users/ada/Library/Mobile Documents/com~apple~CloudDocs/.Trash"
        ));
        assert!(folder("/Volumes/USB Stick/.Trashes/501"));
        assert!(folder("/.Trashes/501"));
        // Someone else's home, a folder that only looks like it, the folder
        // that holds every user's Trash.
        assert!(!folder("/Users/bob/.Trash"));
        assert!(!folder("/Users/ada/Projects/.Trash"));
        assert!(!folder("/Volumes/USB Stick/.Trashes"));
        assert!(!folder("/Volumes/USB Stick/.Trashes/notes"));
        assert!(!folder("/Volumes/USB Stick/old/.Trashes/501"));
        assert!(!folder("/Users/ada"));
    }

    #[test]
    fn items_in_the_trash_are_recognised_at_any_depth() {
        assert!(inside("/Users/ada/.Trash/a.txt"));
        assert!(inside("/Users/ada/.Trash/Old Website/img/logo.png"));
        assert!(inside("/Volumes/USB/.Trashes/501/a.txt"));
        assert!(!inside("/Users/ada/.Trash"));
        assert!(!inside("/Users/ada/.Trash copy/a.txt"));
        assert!(!inside("/Users/ada/Documents/a.txt"));
        assert!(!inside("/Volumes/USB/a.txt"));
    }

    #[test]
    fn every_folder_listed_is_recognised() {
        let home = Path::new(HOME);
        let folders = trash_folders(home, &["/Volumes/USB".into()], 501);
        assert_eq!(folders[0], home.join(".Trash"));
        assert!(folders.contains(&"/Volumes/USB/.Trashes/501".into()));
        assert!(folders.iter().all(|f| is_trash_folder(f, home)));
    }

    #[test]
    fn the_list_joins_the_folders_and_shows_everything_but_finders_file() {
        let dir = tempfile::tempdir().unwrap();
        let (home, drive) = (dir.path().join("home"), dir.path().join("usb"));
        fs::create_dir_all(home.join("Old")).unwrap();
        fs::create_dir_all(&drive).unwrap();
        fs::write(home.join("Old/a.bin"), vec![0; 1000]).unwrap();
        fs::write(home.join(".env"), "secret").unwrap();
        fs::write(home.join(".DS_Store"), "x").unwrap();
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
