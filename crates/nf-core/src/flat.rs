//! Flat view (docs/specs/40-extended-features.md F22): every file below a
//! folder in one list, each named by its path relative to that folder.
//!
//! Only files are listed. Packages (`.app`, `.rtfd`, …) are listed as
//! files and not entered; symbolic links are never followed (a link to a
//! folder is skipped), so link loops can't cause endless walks; unreadable
//! folders are skipped. Blocks: call it from a background thread.

use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::entry::{extension_of, Entry};
use crate::kind::is_package_extension;

/// At most this many files are listed.
pub const FLAT_CAP: usize = 20_000;

#[derive(Debug, Default)]
pub struct FlatListing {
    /// Files below the folder; `name` is the relative path (`sub/a.txt`).
    pub entries: Vec<Entry>,
    /// The cap cut the list short.
    pub truncated: bool,
}

/// List every file below `root` (see the module docs), at most `cap`.
/// A missing or unreadable `root` gives an empty, uncut list.
pub fn list_flat(root: &Path, show_hidden: bool, cap: usize) -> FlatListing {
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    'walk: while let Some((dir, rel)) = stack.pop() {
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        let mut subfolders = Vec::new();
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !show_hidden && (name.starts_with('.') || crate::sys::hidden_meta(&meta)) {
                continue;
            }
            let child_rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let file_type = meta.file_type();
            let is_package = file_type.is_dir()
                && extension_of(&name).is_some_and(|ext| is_package_extension(&ext));
            if file_type.is_dir() && !is_package {
                subfolders.push((entry.path(), child_rel));
                continue;
            }
            if file_type.is_symlink() && entry.path().is_dir() {
                continue;
            }
            if found.len() == cap {
                truncated = true;
                break 'walk;
            }
            found.push((entry.path(), child_rel));
        }
        // Visit sub-folders in name order (the stack pops the last first).
        subfolders.sort_by(|a, b| b.1.cmp(&a.1));
        stack.extend(subfolders);
    }
    let entries = found
        .into_par_iter()
        .filter_map(|(path, rel)| {
            let mut entry = crate::listing::stat_entry(&path).ok()?;
            entry.name = rel;
            Some(entry)
        })
        .collect();
    FlatListing { entries, truncated }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, rel: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    fn names(listing: &FlatListing) -> Vec<String> {
        let mut v: Vec<String> = listing.entries.iter().map(|e| e.name.clone()).collect();
        v.sort();
        v
    }

    #[test]
    fn lists_files_by_relative_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(root, "top.txt");
        touch(root, "a/one.txt");
        touch(root, "a/b/two.txt");
        touch(root, "Tool.app/Contents/Info.plist");
        let listing = list_flat(root, false, FLAT_CAP);
        assert!(!listing.truncated);
        assert_eq!(
            names(&listing),
            vec!["Tool.app", "a/b/two.txt", "a/one.txt", "top.txt"]
        );
        let app = listing
            .entries
            .iter()
            .find(|e| e.name == "Tool.app")
            .unwrap();
        assert!(app.is_package);
        for entry in &listing.entries {
            assert!(entry.path.exists());
            assert_eq!(entry.path, root.join(&entry.name));
        }
    }

    #[test]
    fn cap_cuts_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..10 {
            touch(dir.path(), &format!("d{}/f{i}.txt", i % 3));
        }
        let listing = list_flat(dir.path(), false, 4);
        assert_eq!(listing.entries.len(), 4);
        assert!(listing.truncated);
        let exact = list_flat(dir.path(), false, 10);
        assert_eq!(exact.entries.len(), 10);
        assert!(!exact.truncated);
    }

    #[test]
    fn hidden_folders_are_skipped_unless_shown() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), ".git/config");
        touch(dir.path(), "src/main.rs");
        assert_eq!(
            names(&list_flat(dir.path(), false, 100)),
            vec!["src/main.rs"]
        );
        assert_eq!(
            names(&list_flat(dir.path(), true, 100)),
            vec![".git/config", "src/main.rs"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loops_are_safe() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a/file.txt");
        std::os::unix::fs::symlink(dir.path(), dir.path().join("a/loop")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("a/file.txt"), dir.path().join("link.txt"))
            .unwrap();
        assert_eq!(
            names(&list_flat(dir.path(), false, 100)),
            vec!["a/file.txt", "link.txt"]
        );
    }

    #[test]
    fn missing_folder_is_empty() {
        let listing = list_flat(Path::new("/nonexistent/notfinder/flat"), false, 10);
        assert!(listing.entries.is_empty());
        assert!(!listing.truncated);
    }
}
