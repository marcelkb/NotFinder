//! The disk usage scan (F28 "Scanning"): a parallel walk of a folder on a
//! pool of its own threads, reading each folder with one
//! `getattrlistbulk` call per few hundred entries.
//!
//! * Sizes are bytes allocated on disk, so cloud placeholders count 0 and
//!   compressed files count what they take. A file with several hard links
//!   counts once.
//! * Symlinks aren't followed. The walk stays on the scanned volume: mount
//!   points and automounter triggers are skipped, and so are folders that
//!   are cloud placeholders (listing one would download it).
//! * Folders that can't be read are counted, not fatal.
//! * The tree fills in as the walk goes: each subfolder of the scanned one
//!   joins it when its own walk is done, so a view can draw early.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use super::bulk::{self, BulkEntry, ObjKind};
use super::category::{self, Category};
use super::tree::{Dir, File, Subtree, Tree};
use crate::kind::is_package_extension;

/// Where a scan is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Running,
    Done,
    Cancelled,
    /// The scanned folder itself couldn't be read.
    Failed(String),
}

/// Counters while the walk runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
}

/// A running or finished scan. Cheap to share; dropping the last handle
/// doesn't stop the walk, [`Scan::cancel`] does.
pub struct Scan {
    root: PathBuf,
    tree: RwLock<Tree>,
    phase: Mutex<Phase>,
    started: Instant,
    duration: Mutex<Option<Duration>>,
    files: AtomicU64,
    folders: AtomicU64,
    bytes: AtomicU64,
    cancel: AtomicBool,
    /// Bumped whenever the tree changes.
    version: AtomicU64,
    /// Hard-linked files seen so far, by device and file id.
    links: Mutex<HashSet<(u32, u64)>>,
}

impl std::fmt::Debug for Scan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scan")
            .field("root", &self.root)
            .field("phase", &self.phase())
            .finish()
    }
}

impl Scan {
    /// Start scanning `root` on new threads.
    pub fn start(root: PathBuf) -> Arc<Scan> {
        let name = crate::entry::display_name(&root);
        let scan = Arc::new(Scan {
            tree: RwLock::new(Tree::new(
                root.clone(),
                Dir {
                    name: name.into(),
                    ..Dir::default()
                },
            )),
            root,
            phase: Mutex::new(Phase::Running),
            started: Instant::now(),
            duration: Mutex::new(None),
            files: AtomicU64::new(0),
            folders: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            version: AtomicU64::new(0),
            links: Mutex::new(HashSet::new()),
        });
        let worker = scan.clone();
        let spawned = std::thread::Builder::new()
            .name("nf-disk-usage".into())
            .spawn(move || worker.run());
        if let Err(err) = spawned {
            scan.finish(Phase::Failed(err.to_string()));
        }
        scan
    }

    /// Scan `root` on the calling thread (tests, tools).
    pub fn blocking(root: PathBuf) -> Arc<Scan> {
        let scan = Scan::start(root);
        while scan.phase() == Phase::Running {
            std::thread::sleep(Duration::from_millis(5));
        }
        scan
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().unwrap().clone()
    }

    pub fn is_running(&self) -> bool {
        self.phase() == Phase::Running
    }

    pub fn progress(&self) -> Progress {
        Progress {
            files: self.files.load(Ordering::Relaxed),
            folders: self.folders.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
        }
    }

    /// How long the scan took (`None` while it runs).
    pub fn duration(&self) -> Option<Duration> {
        *self.duration.lock().unwrap()
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    /// Changes whenever the tree does.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// The tree as far as it is known. Don't hold it across a frame: the
    /// walk waits for it to attach the next folder.
    pub fn tree(&self) -> RwLockReadGuard<'_, Tree> {
        self.tree.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Change the tree (an item went to the Trash).
    pub fn tree_mut(&self) -> RwLockWriteGuard<'_, Tree> {
        self.version.fetch_add(1, Ordering::AcqRel);
        self.tree.write().unwrap_or_else(|e| e.into_inner())
    }

    fn finish(&self, phase: Phase) {
        *self.duration.lock().unwrap() = Some(self.started.elapsed());
        *self.phase.lock().unwrap() = phase;
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn run(self: Arc<Self>) {
        let mut entries = Vec::new();
        if let Err(err) = bulk::read_dir(&self.root, &mut entries) {
            return self.finish(Phase::Failed(err.to_string()));
        }
        self.folders.fetch_add(1, Ordering::Relaxed);
        let developer = self.root.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(category::is_developer_dir)
        });
        let (files, subdirs) = self.split(&self.root, entries, developer, None);
        {
            let mut tree = self.tree.write().unwrap();
            let root = tree.root_mut();
            for file in &files {
                root.add_file_totals(file.bytes, file.category);
            }
            root.keep_files(files);
            root.modified = std::fs::metadata(&self.root)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
        }
        self.version.fetch_add(1, Ordering::AcqRel);

        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .saturating_sub(2)
            .max(2);
        let pool = match rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("nf-disk-usage-{i}"))
            .build()
        {
            Ok(pool) => pool,
            Err(err) => return self.finish(Phase::Failed(err.to_string())),
        };
        let (tx, rx) = mpsc::channel();
        for sub in subdirs {
            let (tx, scan) = (tx.clone(), self.clone());
            pool.spawn(move || {
                let subtree = scan.walk(sub);
                tx.send(subtree).ok();
            });
        }
        drop(tx);
        for subtree in rx {
            if self.cancelled() {
                continue;
            }
            self.tree.write().unwrap().attach(Tree::ROOT, subtree);
            self.version.fetch_add(1, Ordering::AcqRel);
        }
        let phase = if self.cancelled() {
            Phase::Cancelled
        } else {
            Phase::Done
        };
        self.finish(phase);
    }

    /// Sort a folder's entries into files (with their categories) and the
    /// subfolders to walk.
    fn split(
        &self,
        folder: &Path,
        entries: Vec<BulkEntry>,
        developer: bool,
        package: Option<Category>,
    ) -> (Vec<File>, Vec<SubDir>) {
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        let mut bytes = 0u64;
        for entry in entries {
            match entry.kind {
                ObjKind::Dir => {
                    if entry.is_mount || entry.dataless {
                        continue;
                    }
                    let developer = developer || category::is_developer_dir(&entry.name);
                    let package = package.or_else(|| {
                        crate::entry::extension_of(&entry.name)
                            .filter(|ext| is_package_extension(ext))
                            .map(|_| category::of_package(&entry.name, developer))
                    });
                    subdirs.push(SubDir {
                        path: folder.join(&entry.name),
                        name: entry.name.into(),
                        modified: entry.modified,
                        developer,
                        package,
                    });
                }
                _ => {
                    let allocated = if entry.link_count > 1 && !self.first_link(&entry) {
                        0
                    } else {
                        entry.allocated
                    };
                    bytes += allocated;
                    files.push(File {
                        category: package
                            .unwrap_or_else(|| category::of_file(&entry.name, developer)),
                        name: entry.name.into(),
                        bytes: allocated,
                        modified: entry.modified,
                        accessed: entry.accessed,
                    });
                }
            }
        }
        self.files.fetch_add(files.len() as u64, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        (files, subdirs)
    }

    /// Whether this is the first time a hard-linked file is seen.
    fn first_link(&self, entry: &BulkEntry) -> bool {
        self.links
            .lock()
            .unwrap()
            .insert((entry.device, entry.file_id))
    }

    /// Walk one folder and everything below it.
    fn walk(&self, sub: SubDir) -> Subtree {
        let mut dir = Dir {
            name: sub.name,
            modified: sub.modified,
            ..Dir::default()
        };
        if self.cancelled() {
            return Subtree {
                dir,
                children: Vec::new(),
            };
        }
        let mut entries = Vec::new();
        if bulk::read_dir(&sub.path, &mut entries).is_err() {
            dir.unreadable = true;
            dir.unreadable_count = 1;
            return Subtree {
                dir,
                children: Vec::new(),
            };
        }
        self.folders.fetch_add(1, Ordering::Relaxed);
        let (files, subdirs) = self.split(&sub.path, entries, sub.developer, sub.package);
        let children: Vec<Subtree> = subdirs.into_par_iter().map(|s| self.walk(s)).collect();
        for file in &files {
            dir.add_file_totals(file.bytes, file.category);
        }
        for child in &children {
            dir.bytes += child.dir.bytes;
            dir.file_count += child.dir.file_count;
            dir.unreadable_count += child.dir.unreadable_count;
            for (total, add) in dir.by_category.iter_mut().zip(child.dir.by_category) {
                *total += add;
            }
        }
        if sub.package.is_some() {
            // A package (or a folder inside one) is a single item: keep the
            // totals, drop the details. The package's own folder says what
            // it is.
            dir.rest_count = dir.file_count;
            dir.rest_bytes = dir.bytes;
            dir.package = sub.package;
            return Subtree {
                dir,
                children: Vec::new(),
            };
        }
        dir.keep_files(files);
        Subtree { dir, children }
    }
}

/// A folder waiting to be walked.
struct SubDir {
    path: PathBuf,
    name: Box<str>,
    modified: i64,
    developer: bool,
    package: Option<Category>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn scans_a_folder_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("movie.mov"), vec![1u8; 300_000]).unwrap();
        fs::create_dir_all(root.join("code/node_modules/pkg")).unwrap();
        fs::write(
            root.join("code/node_modules/pkg/index.js"),
            vec![1u8; 50_000],
        )
        .unwrap();
        fs::create_dir_all(root.join("Tool.app/Contents/MacOS")).unwrap();
        fs::write(root.join("Tool.app/Contents/MacOS/tool"), vec![1u8; 80_000]).unwrap();
        fs::write(root.join("Tool.app/Contents/Info.plist"), b"<plist/>").unwrap();

        let scan = Scan::blocking(root.clone());
        assert_eq!(scan.phase(), Phase::Done);
        let tree = scan.tree();
        let top = tree.dir(Tree::ROOT);
        assert_eq!(top.file_count, 4);
        assert_eq!(scan.progress().files, 4);
        assert!(top.by_category[Category::Developer.index()] >= 50_000);

        // The app is one item: totals, no details.
        let app = tree.find(&root.join("Tool.app")).unwrap();
        let app = tree.dir(app);
        assert_eq!(app.package, Some(Category::App));
        assert!(app.dirs.is_empty() && app.files.is_empty());
        assert_eq!(app.file_count, 2);
        assert!(app.bytes >= 80_000);
        assert_eq!(top.bytes, scan.progress().bytes);
    }

    #[test]
    // Windows reads no link counts in bulk yet, so it counts each link
    // (docs/WINDOWS-PORT.md, section 6).
    #[cfg(target_os = "macos")]
    fn hard_links_count_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("movie.mov"), vec![1u8; 300_000]).unwrap();
        fs::create_dir(root.join("code")).unwrap();
        fs::hard_link(root.join("movie.mov"), root.join("code/movie-link.mov")).unwrap();
        let scan = Scan::blocking(root.clone());
        let tree = scan.tree();
        let movie = tree.find_item(&root.join("movie.mov")).unwrap();
        let link = tree.find_item(&root.join("code/movie-link.mov")).unwrap();
        assert!(tree.item_bytes(movie) + tree.item_bytes(link) >= 300_000);
        assert_eq!(tree.item_bytes(movie).min(tree.item_bytes(link)), 0);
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
        fs::write(locked.join("secret"), b"x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let scan = Scan::blocking(root.clone());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        let tree = scan.tree();
        assert_eq!(tree.dir(Tree::ROOT).unreadable_count, 1);
        let locked = tree.find(&root.join("locked")).unwrap();
        assert!(tree.dir(locked).unreadable);
    }

    #[test]
    fn a_missing_folder_fails() {
        let scan = Scan::blocking(PathBuf::from("/does/not/exist/nf-du"));
        assert!(matches!(scan.phase(), Phase::Failed(_)));
    }
}
