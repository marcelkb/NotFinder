//! Walking the searched folder (spec 40 F32): subfolders in parallel, down
//! to the chosen depth, not into excluded folders, packages, hidden
//! folders (unless asked) or other volumes, without following symlinks.
//! Hits are collected in a [`FindJob`] that the tab reads while the walk
//! runs.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use rayon::prelude::*;

use super::content::Needle;
use super::spec::{Candidate, FindSpec};
use crate::operators::MediaReader;
use crate::query::MediaMatcher;

/// A running or finished search.
#[derive(Default)]
pub struct FindJob {
    hits: Mutex<Vec<PathBuf>>,
    scanned: AtomicUsize,
    cloud_skipped: AtomicUsize,
    stop: AtomicBool,
    done: AtomicBool,
}

impl FindJob {
    /// The hits so far, in the order they were found.
    pub fn hits(&self) -> Vec<PathBuf> {
        self.hits_from(0)
    }

    /// The hits found after the first `start`.
    pub fn hits_from(&self, start: usize) -> Vec<PathBuf> {
        self.hits
            .lock()
            .map(|h| h.get(start..).map(<[PathBuf]>::to_vec).unwrap_or_default())
            .unwrap_or_default()
    }

    pub fn hit_count(&self) -> usize {
        self.hits.lock().map(|h| h.len()).unwrap_or(0)
    }

    /// Items looked at so far.
    pub fn scanned(&self) -> usize {
        self.scanned.load(Ordering::Relaxed)
    }

    /// Cloud-only files whose contained text wasn't searched (reading them
    /// would download them; [`FindSpec::read_cloud`]).
    pub fn cloud_skipped(&self) -> usize {
        self.cloud_skipped.load(Ordering::Relaxed)
    }

    /// Ask the walk to stop; it keeps the hits it has.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    fn add(&self, path: PathBuf) {
        if let Ok(mut hits) = self.hits.lock() {
            hits.push(path);
        }
    }
}

/// What every folder of one walk shares.
struct Walk<'a> {
    spec: &'a FindSpec,
    needle: Option<Needle>,
    media: MediaMatcher,
    read_media: &'a MediaReader,
    job: &'a FindJob,
}

/// Run `spec`, collecting into `job`; `read_media` reads a file's
/// metadata for Date Taken and the metadata criteria. Blocks; run it off
/// the main thread.
pub fn run(spec: &FindSpec, job: &FindJob, read_media: &MediaReader) {
    let walk = Walk {
        spec,
        needle: spec.text.as_deref().map(Needle::new),
        media: spec.media_matcher(),
        read_media,
        job,
    };
    if let Ok(root) = std::fs::metadata(&spec.root) {
        let device = nf_core::sys::identity_of(&spec.root, &root).0;
        walk.folder(&spec.root, device, 0);
    }
    job.done.store(true, Ordering::Release);
}

impl Walk<'_> {
    fn folder(&self, dir: &Path, device: u64, level: usize) {
        if self.job.is_stopped() {
            return;
        }
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        let subfolders: Vec<(PathBuf, u64)> = read
            .flatten()
            .filter_map(|entry| {
                self.job.scanned.fetch_add(1, Ordering::Relaxed);
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // `DirEntry::metadata` doesn't follow symlinks.
                let meta = entry.metadata().ok()?;
                let hidden = name.starts_with('.') || nf_core::sys::hidden_meta(&meta);
                if (hidden && !self.spec.include_hidden) || self.spec.excludes_name(&name) {
                    return None;
                }
                let path = entry.path();
                self.test(&path, &name, &meta);
                let deeper = self.spec.depth.is_none_or(|depth| level < depth);
                (meta.is_dir() && deeper && enters(&path, &name, &meta, device)).then(|| {
                    let device = nf_core::sys::identity_of(&path, &meta).0;
                    (path, device)
                })
            })
            .collect();
        subfolders
            .par_iter()
            .for_each(|(sub, device)| self.folder(sub, *device, level + 1));
    }

    /// Add the item to the hits if it matches. The cheap filters first,
    /// then the metadata, then the contained text.
    fn test(&self, path: &Path, name: &str, meta: &Metadata) {
        let is_dir = meta.is_dir();
        let item = Candidate {
            name,
            is_dir,
            size: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            opened: meta.accessed().ok().filter(|t| *t > SystemTime::UNIX_EPOCH),
        };
        if !self.spec.accepts(&item) {
            return;
        }
        if self.spec.needs_media() {
            let media = (self.read_media)(path, name, is_dir, false);
            if !self.spec.accepts_media(&self.media, media.as_ref()) {
                return;
            }
        }
        if let Some(needle) = &self.needle {
            if skips_text(nf_core::sys::dataless_meta(meta), self.spec.read_cloud) {
                self.job.cloud_skipped.fetch_add(1, Ordering::Relaxed);
                return;
            }
            if !needle.in_file(path, meta.len()) {
                return;
            }
        }
        self.job.add(path.to_path_buf());
    }
}

/// Whether a file's contained text is left unsearched: a cloud-only file
/// (`SF_DATALESS`, its contents in the cloud), unless reading it, which
/// downloads it, was asked for.
fn skips_text(dataless: bool, read_cloud: bool) -> bool {
    dataless && !read_cloud
}

/// Whether the walk goes into a subfolder: not into packages (an app, a
/// library: the package itself can be a hit) and not onto another volume
/// mounted there. Firmlinks (`/Users` on the boot volume) are entered.
fn enters(path: &Path, name: &str, meta: &Metadata, parent_device: u64) -> bool {
    let package = nf_core::entry::extension_of(name)
        .is_some_and(|ext| nf_core::kind::is_package_extension(&ext));
    if package {
        return false;
    }
    nf_core::sys::identity_of(path, meta).0 == parent_device
        || nf_core::space::space_info(path).is_ok_and(|info| info.mount_point != path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::pattern_list;
    use nf_core::media::MediaMeta;

    fn no_media(_: &Path, _: &str, _: bool, _: bool) -> Option<MediaMeta> {
        None
    }

    /// a.txt, sub/b.txt (contains "Needle"), sub/deep/c.txt, skip/d.txt
    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        std::fs::create_dir_all(root.join("skip")).unwrap();
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        std::fs::write(root.join("sub/b.txt"), "a Needle here").unwrap();
        std::fs::write(root.join("sub/deep/c.txt"), "deep").unwrap();
        std::fs::write(root.join("skip/d.txt"), "needle").unwrap();
        dir
    }

    fn found(spec: FindSpec) -> Vec<String> {
        let job = FindJob::default();
        run(&spec, &job, &no_media);
        assert!(job.is_done());
        let root = spec.root.clone();
        let mut names: Vec<String> = job
            .hits()
            .iter()
            // "/" on every platform, so the expectations read the same.
            .map(|p| {
                let relative = p.strip_prefix(&root).unwrap();
                relative.to_string_lossy().replace('\\', "/")
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn finds_by_name_down_to_the_depth() {
        let dir = tree();
        let spec = |depth| FindSpec {
            root: dir.path().to_path_buf(),
            names: pattern_list("*.txt"),
            depth,
            ..Default::default()
        };
        assert_eq!(found(spec(Some(0))), vec!["a.txt"]);
        assert_eq!(
            found(spec(Some(1))),
            vec!["a.txt", "skip/d.txt", "sub/b.txt"]
        );
        assert_eq!(found(spec(None)).len(), 4);
    }

    #[test]
    fn excluded_folders_are_not_searched() {
        let dir = tree();
        let spec = FindSpec {
            root: dir.path().to_path_buf(),
            names: pattern_list("*.txt"),
            excludes: pattern_list("skip;deep"),
            ..Default::default()
        };
        assert_eq!(found(spec), vec!["a.txt", "sub/b.txt"]);
    }

    #[test]
    fn text_is_searched_in_files() {
        let dir = tree();
        let spec = FindSpec {
            root: dir.path().to_path_buf(),
            text: Some("needle".into()),
            ..Default::default()
        };
        assert_eq!(found(spec), vec!["skip/d.txt", "sub/b.txt"]);
    }

    #[test]
    fn folders_are_found_by_name() {
        let dir = tree();
        let spec = FindSpec {
            root: dir.path().to_path_buf(),
            names: pattern_list("deep"),
            ..Default::default()
        };
        assert_eq!(found(spec), vec!["sub/deep"]);
    }

    #[test]
    fn a_stopped_job_ends_early_and_keeps_its_hits() {
        let dir = tree();
        let job = FindJob::default();
        job.stop();
        run(
            &FindSpec {
                root: dir.path().to_path_buf(),
                ..Default::default()
            },
            &job,
            &no_media,
        );
        assert!(job.is_done());
        assert_eq!(job.hit_count(), 0);
    }

    #[test]
    fn hidden_items_and_packages_are_not_entered() {
        let dir = tree();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::write(root.join(".git/objects/x.txt"), "x").unwrap();
        std::fs::write(root.join(".env.txt"), "x").unwrap();
        std::fs::create_dir_all(root.join("Tool.app/Contents")).unwrap();
        std::fs::write(root.join("Tool.app/Contents/info.txt"), "x").unwrap();
        let spec = |include_hidden| FindSpec {
            root: root.to_path_buf(),
            names: pattern_list("*.txt;*.app"),
            include_hidden,
            ..Default::default()
        };
        let found_hidden = found(spec(true));
        assert!(found_hidden.contains(&".git/objects/x.txt".to_string()));
        assert!(found_hidden.contains(&".env.txt".to_string()));
        let plain = found(spec(false));
        assert!(!plain
            .iter()
            .any(|p| p.contains(".git") || p.contains(".env")));
        // The package is a hit; what's inside isn't searched.
        assert!(plain.contains(&"Tool.app".to_string()));
        assert!(!plain.iter().any(|p| p.starts_with("Tool.app/")));
    }

    #[test]
    fn hidden_flag_hides_too() {
        let dir = tree();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "x").unwrap();
        let ok = std::process::Command::new("chflags")
            .arg("hidden")
            .arg(&secret)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return;
        }
        let spec = FindSpec {
            root: dir.path().to_path_buf(),
            names: pattern_list("secret"),
            ..Default::default()
        };
        assert!(found(spec).is_empty());
    }

    #[test]
    fn metadata_is_read_for_files_that_pass_the_rest() {
        let dir = tree();
        let spec = FindSpec {
            root: dir.path().to_path_buf(),
            names: pattern_list("*.txt"),
            media: crate::query::MediaQuery {
                pages: Some(crate::query::IntRange {
                    min: Some(2),
                    max: None,
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        // A reader must be 'static (MediaReader): the count is shared.
        let read = std::sync::Arc::new(AtomicUsize::new(0));
        let counter = read.clone();
        let pages = move |path: &Path, _: &str, is_dir: bool, _: bool| {
            assert!(!is_dir);
            counter.fetch_add(1, Ordering::Relaxed);
            let pages = if path.ends_with("b.txt") { 3 } else { 1 };
            Some(MediaMeta {
                pages: Some(pages),
                ..Default::default()
            })
        };
        let job = FindJob::default();
        run(&spec, &job, &pages);
        assert_eq!(job.hits(), vec![dir.path().join("sub/b.txt")]);
        // a, b, c and d: only the four .txt files were read.
        assert_eq!(read.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn cloud_only_files_are_read_only_when_asked() {
        assert!(skips_text(true, false));
        assert!(!skips_text(true, true));
        assert!(!skips_text(false, false));
    }

    #[test]
    fn hits_are_handed_out_from_a_start() {
        let job = FindJob::default();
        job.add("a".into());
        job.add("b".into());
        assert_eq!(job.hits_from(1), vec![PathBuf::from("b")]);
        assert!(job.hits_from(2).is_empty());
        assert!(job.hits_from(9).is_empty());
    }
}
