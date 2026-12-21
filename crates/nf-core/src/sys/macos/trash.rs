//! Where macOS keeps the Trash: `~/.Trash` for the startup disk, one for
//! iCloud Drive, and `.Trashes/<user id>` on every other drive. Reading
//! `~/.Trash` needs Full Disk Access.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::entry::Entry;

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

/// Leave Finder's own file out of the Trash list.
pub fn tidy_trash_entries(entries: &mut Vec<Entry>) {
    entries.retain(|entry| entry.name != FINDER_FILE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trash::{is_in_trash, list};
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
    fn finders_own_file_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".DS_Store"), "x").unwrap();
        fs::write(dir.path().join("a.txt"), "a").unwrap();
        let items = list(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "a.txt");
    }
}
