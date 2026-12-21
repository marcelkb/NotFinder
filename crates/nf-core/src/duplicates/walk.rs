//! The files a duplicate search compares (F29 "Searching"): a parallel walk
//! below the searched folder.
//!
//! It leaves out what must not be offered for deletion, because removing it
//! would break an app, a library or a project: hidden items, packages and
//! everything inside them, developer folders, and the system's own folders
//! (the home folder's `Library`; `System`, `usr` and the like at the disk's
//! root). It also leaves out what can't or shouldn't be read: cloud
//! placeholders (reading one downloads it), mount points (other volumes),
//! symlinks and anything that isn't a plain file; and what isn't worth it,
//! files under [`MIN_SIZE`]. A file with several hard links is taken once.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;

use crate::disk_usage::bulk::{self, BulkEntry, ObjKind};
use crate::disk_usage::category::is_developer_dir;
use crate::kind::is_package_extension;

/// Files smaller than this (in bytes) aren't compared.
pub const MIN_SIZE: u64 = 1024;

/// Folders at the root of the startup disk that hold the system, not the
/// user's files.
const SYSTEM_AT_ROOT: &[&str] = &[
    "System", "Library", "private", "usr", "bin", "sbin", "cores", "opt", "Volumes", "dev",
];

/// A file worth comparing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Candidate {
    pub path: PathBuf,
    /// Length of its data in bytes.
    pub len: u64,
    /// Modification time, seconds since 1970.
    pub modified: i64,
}

/// What the walk has done so far.
#[derive(Debug, Default)]
pub(super) struct WalkCounters {
    /// Files found worth comparing.
    pub files: AtomicU64,
    pub folders: AtomicU64,
    /// Folders that couldn't be read.
    pub unreadable: AtomicU64,
}

pub(super) struct Walker<'a> {
    root: &'a Path,
    home_library: PathBuf,
    cancel: &'a AtomicBool,
    counters: &'a WalkCounters,
    /// Hard-linked files seen so far, by device and file id.
    links: Mutex<HashSet<(u32, u64)>>,
    found: Mutex<Vec<Candidate>>,
}

impl<'a> Walker<'a> {
    pub fn new(root: &'a Path, cancel: &'a AtomicBool, counters: &'a WalkCounters) -> Self {
        Walker {
            root,
            home_library: crate::places::home_dir().join("Library"),
            cancel,
            counters,
            links: Mutex::new(HashSet::new()),
            found: Mutex::new(Vec::new()),
        }
    }

    /// Every file worth comparing below the root, in no particular order.
    /// Runs its folders on the current rayon pool. Fails only when the root
    /// itself can't be read.
    pub fn run(self) -> io::Result<Vec<Candidate>> {
        let mut entries = Vec::new();
        bulk::read_dir(self.root, &mut entries)?;
        self.counters.folders.fetch_add(1, Ordering::Relaxed);
        let subdirs = self.take(self.root, entries);
        subdirs.into_par_iter().for_each(|dir| self.walk(dir));
        Ok(self.found.into_inner().unwrap_or_else(|e| e.into_inner()))
    }

    /// Walk one folder and everything below it.
    fn walk(&self, dir: PathBuf) {
        if self.cancel.load(Ordering::Relaxed) {
            return;
        }
        let mut entries = Vec::new();
        if bulk::read_dir(&dir, &mut entries).is_err() {
            self.counters.unreadable.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.counters.folders.fetch_add(1, Ordering::Relaxed);
        let subdirs = self.take(&dir, entries);
        subdirs.into_par_iter().for_each(|sub| self.walk(sub));
    }

    /// Keep a folder's files worth comparing; return the subfolders to walk.
    fn take(&self, folder: &Path, entries: Vec<BulkEntry>) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        for entry in entries {
            if is_hidden(&entry) || entry.dataless {
                continue;
            }
            match entry.kind {
                ObjKind::Dir => {
                    if entry.is_mount || is_developer_dir(&entry.name) || is_package(&entry.name) {
                        continue;
                    }
                    let path = folder.join(&entry.name);
                    if !self.is_system_folder(&path) {
                        subdirs.push(path);
                    }
                }
                ObjKind::File => {
                    let path = folder.join(&entry.name);
                    let len = length(&entry, &path);
                    if len < MIN_SIZE || (entry.link_count > 1 && !self.first_link(&entry)) {
                        continue;
                    }
                    files.push(Candidate {
                        path,
                        len,
                        modified: entry.modified,
                    });
                }
                ObjKind::Symlink | ObjKind::Other => {}
            }
        }
        if !files.is_empty() {
            self.counters
                .files
                .fetch_add(files.len() as u64, Ordering::Relaxed);
            self.found
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(files);
        }
        subdirs
    }

    /// The home folder's Library, and the system folders at the disk's
    /// root. Only met below the searched folder: searching one of them
    /// directly compares it.
    fn is_system_folder(&self, path: &Path) -> bool {
        if path == self.home_library {
            return true;
        }
        path.parent() == Some(Path::new("/"))
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| SYSTEM_AT_ROOT.contains(&n))
    }

    /// Whether this is the first time a hard-linked file is seen.
    fn first_link(&self, entry: &BulkEntry) -> bool {
        self.links
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((entry.device, entry.file_id))
    }
}

fn is_hidden(entry: &BulkEntry) -> bool {
    entry.name.starts_with('.') || entry.hidden
}

fn is_package(name: &str) -> bool {
    crate::entry::extension_of(name).is_some_and(|ext| is_package_extension(&ext))
}

/// A file's data length. File systems that don't report it in bulk (but
/// allocate space for the file) are asked once more.
fn length(entry: &BulkEntry, path: &Path) -> u64 {
    if entry.length == 0 && entry.allocated > 0 {
        return std::fs::symlink_metadata(path)
            .map(|m| m.len())
            .unwrap_or(0);
    }
    entry.length
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn walk(root: &Path) -> Vec<Candidate> {
        let cancel = AtomicBool::new(false);
        let counters = WalkCounters::default();
        let mut found = Walker::new(root, &cancel, &counters).run().unwrap();
        found.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(counters.files.load(Ordering::Relaxed), found.len() as u64);
        found
    }

    fn names(found: &[Candidate], root: &Path) -> Vec<String> {
        found
            .iter()
            .map(|c| {
                let relative = c.path.strip_prefix(root).unwrap();
                relative.to_string_lossy().replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn takes_plain_files_and_leaves_out_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let kb = vec![1u8; 2048];
        fs::write(root.join("a.jpg"), &kb).unwrap();
        fs::write(root.join("tiny.txt"), b"too small").unwrap();
        fs::write(root.join(".hidden.jpg"), &kb).unwrap();
        fs::create_dir_all(root.join("Photos/2024")).unwrap();
        fs::write(root.join("Photos/2024/b.jpg"), &kb).unwrap();
        fs::create_dir_all(root.join(".cache")).unwrap();
        fs::write(root.join(".cache/c.jpg"), &kb).unwrap();
        fs::create_dir_all(root.join("project/node_modules/x")).unwrap();
        fs::write(root.join("project/node_modules/x/d.js"), &kb).unwrap();
        fs::write(root.join("project/e.js"), &kb).unwrap();
        fs::create_dir_all(root.join("Tool.app/Contents")).unwrap();
        fs::write(root.join("Tool.app/Contents/f.bin"), &kb).unwrap();
        fs::create_dir_all(root.join("Pics.photoslibrary/originals")).unwrap();
        fs::write(root.join("Pics.photoslibrary/originals/g.jpg"), &kb).unwrap();
        crate::sys::symlink(&root.join("a.jpg"), &root.join("link.jpg")).unwrap();

        let found = walk(&root);
        let mut names = names(&found, &root);
        names.sort();
        assert_eq!(names, vec!["Photos/2024/b.jpg", "a.jpg", "project/e.js"]);
        assert!(found.iter().all(|c| c.len == 2048));
        assert!(found.iter().all(|c| c.modified > 0));
    }

    #[test]
    // Windows reads no link counts in bulk yet, so it counts each link
    // (docs/WINDOWS-PORT.md, section 6).
    #[cfg(target_os = "macos")]
    fn hard_links_are_taken_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("a.jpg"), vec![1u8; 2048]).unwrap();
        fs::create_dir(root.join("Photos")).unwrap();
        fs::hard_link(root.join("a.jpg"), root.join("Photos/a-link.jpg")).unwrap();
        // One of the two, whichever the walk met first.
        assert_eq!(walk(&root).len(), 1);
    }

    #[test]
    fn system_folders_are_left_out_only_below_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let cancel = AtomicBool::new(false);
        let counters = WalkCounters::default();
        let walker = Walker::new(&root, &cancel, &counters);
        assert!(walker.is_system_folder(&crate::places::home_dir().join("Library")));
        assert!(walker.is_system_folder(Path::new("/System")));
        assert!(walker.is_system_folder(Path::new("/usr")));
        assert!(!walker.is_system_folder(Path::new("/Users")));
        assert!(!walker.is_system_folder(&root.join("Library")));
        assert!(!walker.is_system_folder(Path::new("/Users/x/Documents/System")));
    }

    #[test]
    // Unix permission bits: Windows has no such mode.
    #[cfg(unix)]
    fn unreadable_folders_are_counted() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let locked = root.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("secret.bin"), vec![0u8; 4096]).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let cancel = AtomicBool::new(false);
        let counters = WalkCounters::default();
        let found = Walker::new(&root, &cancel, &counters).run().unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(found.is_empty());
        assert_eq!(counters.unreadable.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_missing_root_fails() {
        let cancel = AtomicBool::new(false);
        let counters = WalkCounters::default();
        let walker = Walker::new(Path::new("/does/not/exist/nf-dup"), &cancel, &counters);
        assert!(walker.run().is_err());
    }
}
