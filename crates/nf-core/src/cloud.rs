//! Cloud drives (docs/specs/23-cloud-drives.md): where iCloud Drive and the
//! File Provider stores (Dropbox, Google Drive, OneDrive, Box, ...) live,
//! their sidebar labels, which paths count as "cloud", and each item's
//! online-only state, which the file views draw as a sync badge.
//!
//! The scans and [`is_dataless`] touch the disk; everything else is pure.
//! Call the blocking functions off the UI thread, except [`is_dataless`],
//! which is one local `lstat` and is meant to be called lazily at draw
//! time through a [`StatusCache`] (spec 23 "Sync badges").

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Label of iCloud Drive in the sidebar and in notices.
pub const ICLOUD_LABEL: &str = "iCloud Drive";

/// How long a cached online-only answer stays fresh.
pub const STATUS_TTL: Duration = Duration::from_secs(3);
/// At most this many paths are cached.
pub const STATUS_CACHE_CAP: usize = 20_000;
/// Download Contents fetches at most this many files.
pub const MAX_DOWNLOAD_FILES: usize = 2_000;
/// Free Up Space evicts at most this many files.
pub const MAX_EVICT_FILES: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudKind {
    /// `~/Library/Mobile Documents` (iCloud Drive and app containers).
    ICloud,
    /// A File Provider store in `~/Library/CloudStorage`.
    FileProvider,
    /// A pre-File-Provider `~/Dropbox` folder. Listed in the sidebar, but
    /// its files are ordinary local files (no badges, no actions).
    LegacyDropbox,
}

/// A cloud location shown in the sidebar's Cloud section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudLocation {
    pub label: String,
    pub path: PathBuf,
    pub kind: CloudKind,
}

pub fn mobile_documents_dir(home: &Path) -> PathBuf {
    home.join("Library/Mobile Documents")
}

pub fn icloud_drive_dir(home: &Path) -> PathBuf {
    mobile_documents_dir(home).join("com~apple~CloudDocs")
}

pub fn cloud_storage_dir(home: &Path) -> PathBuf {
    home.join("Library/CloudStorage")
}

/// The sidebar label of a `~/Library/CloudStorage` folder and the rest of
/// its name: `OneDrive-Personal` → ("OneDrive", "Personal"),
/// `GoogleDrive-me@example.com` → ("Google Drive", "me@example.com").
pub fn provider_label(folder_name: &str) -> (String, Option<String>) {
    let (head, rest) = match folder_name.split_once('-') {
        Some((head, rest)) => (head, Some(rest.to_string()).filter(|r| !r.is_empty())),
        None => (folder_name, None),
    };
    let label = match head {
        "GoogleDrive" => "Google Drive".to_string(),
        "" => folder_name.to_string(),
        other => other.to_string(),
    };
    (label, rest)
}

/// Build the Cloud section from what a scan found (pure, see
/// [`scan_locations`]): iCloud Drive first, then the File Provider stores
/// sorted by label, then a legacy `~/Dropbox` unless a store is already
/// labelled "Dropbox". Two stores with the same label get the rest of their
/// folder name appended ("OneDrive — Personal", "OneDrive — Contoso").
pub fn locations_from_scan(
    home: &Path,
    has_icloud: bool,
    storage_names: &[String],
    has_legacy_dropbox: bool,
) -> Vec<CloudLocation> {
    let mut out = Vec::new();
    if has_icloud {
        out.push(CloudLocation {
            label: ICLOUD_LABEL.to_string(),
            path: icloud_drive_dir(home),
            kind: CloudKind::ICloud,
        });
    }
    let storage = cloud_storage_dir(home);
    let mut stores: Vec<(String, Option<String>, &String)> = storage_names
        .iter()
        .filter(|name| !name.starts_with('.') && !name.is_empty())
        .map(|name| {
            let (label, rest) = provider_label(name);
            (label, rest, name)
        })
        .collect();
    stores.sort_by(|a, b| {
        crate::natural::natural_cmp(&a.0, &b.0).then_with(|| crate::natural::natural_cmp(a.2, b.2))
    });
    for (label, rest, name) in &stores {
        let duplicate = stores.iter().filter(|(other, ..)| other == label).count() > 1;
        let label = match (duplicate, rest) {
            (true, Some(rest)) => format!("{label} — {rest}"),
            _ => label.clone(),
        };
        out.push(CloudLocation {
            label,
            path: storage.join(name),
            kind: CloudKind::FileProvider,
        });
    }
    let has_dropbox = stores.iter().any(|(label, ..)| label == "Dropbox");
    if has_legacy_dropbox && !has_dropbox {
        out.push(CloudLocation {
            label: "Dropbox".to_string(),
            path: home.join("Dropbox"),
            kind: CloudKind::LegacyDropbox,
        });
    }
    out
}

/// Find the cloud locations on this Mac. Blocks on the file system.
pub fn scan_locations(home: &Path) -> Vec<CloudLocation> {
    let has_icloud = icloud_drive_dir(home).is_dir();
    let storage_names: Vec<String> = match std::fs::read_dir(cloud_storage_dir(home)) {
        Ok(read) => read
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    let has_legacy_dropbox = home.join("Dropbox").is_dir();
    locations_from_scan(home, has_icloud, &storage_names, has_legacy_dropbox)
}

/// The cloud store that contains a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudRoot {
    pub kind: CloudKind,
    /// The store's folder: `~/Library/Mobile Documents/<container>` or
    /// `~/Library/CloudStorage/<Provider-account>`.
    pub root: PathBuf,
    /// Name used in labels and notices ("iCloud Drive", "Dropbox", ...).
    pub provider: String,
}

/// Which cloud store `path` is in, if any (spec 23 "Which paths count as
/// cloud"). Pure: only looks at the path.
pub fn cloud_root(path: &Path, home: &Path) -> Option<CloudRoot> {
    let mobile = mobile_documents_dir(home);
    if let Ok(rest) = path.strip_prefix(&mobile) {
        let container = rest.components().next()?;
        return Some(CloudRoot {
            kind: CloudKind::ICloud,
            root: mobile.join(container),
            provider: ICLOUD_LABEL.to_string(),
        });
    }
    let storage = cloud_storage_dir(home);
    if let Ok(rest) = path.strip_prefix(&storage) {
        let store = rest.components().next()?;
        let name = store.as_os_str().to_string_lossy();
        if name.starts_with('.') {
            return None;
        }
        return Some(CloudRoot {
            kind: CloudKind::FileProvider,
            root: storage.join(store),
            provider: provider_label(&name).0,
        });
    }
    None
}

/// True for paths inside a cloud store (iCloud or File Provider).
pub fn is_cloud_path(path: &Path, home: &Path) -> bool {
    cloud_root(path, home).is_some()
}

/// True if the item is an online-only placeholder (its bytes are in the
/// cloud). One local `lstat`; placeholders themselves are on disk.
pub fn is_dataless(path: &Path) -> io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    Ok(crate::sys::dataless_meta(&meta))
}

/// What to collect below a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Collect {
    /// Online-only files (to download).
    OnlineOnly,
    /// Files whose contents are on disk (to evict).
    Downloaded,
}

/// The files below `root` (or `root` itself if it is a file) in the given
/// state, at most `cap` of them. Hidden files and symlinks are skipped;
/// folders are walked, not returned. Blocks on the file system.
pub fn collect_files(root: &Path, want: Collect, cap: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(meta) = std::fs::symlink_metadata(root) else {
        return out;
    };
    if !meta.is_dir() {
        if wants(root, &meta, want) {
            out.push(root.to_path_buf());
        }
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(|e| e.ok()) {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if wants(&path, &meta, want) {
                out.push(path);
                if out.len() >= cap {
                    return out;
                }
            }
        }
    }
    out
}

fn wants(_path: &Path, meta: &std::fs::Metadata, want: Collect) -> bool {
    let dataless = crate::sys::dataless_meta(meta);
    match want {
        Collect::OnlineOnly => dataless,
        Collect::Downloaded => !dataless,
    }
}

/// A small time-limited cache of per-path answers (online-only state for
/// badges): entries expire after `ttl`; when `cap` is reached, expired
/// entries are dropped first, and everything if that isn't enough.
pub struct StatusCache<V> {
    entries: HashMap<PathBuf, (Instant, V)>,
    ttl: Duration,
    cap: usize,
}

impl<V: Clone> StatusCache<V> {
    pub fn new(ttl: Duration, cap: usize) -> Self {
        StatusCache {
            entries: HashMap::new(),
            ttl,
            cap: cap.max(1),
        }
    }

    /// The cached value if it is still fresh at `now`.
    pub fn get(&self, path: &Path, now: Instant) -> Option<V> {
        self.entries
            .get(path)
            .filter(|(at, _)| now.saturating_duration_since(*at) < self.ttl)
            .map(|(_, value)| value.clone())
    }

    pub fn insert(&mut self, path: PathBuf, value: V, now: Instant) {
        if self.entries.len() >= self.cap && !self.entries.contains_key(&path) {
            let ttl = self.ttl;
            self.entries
                .retain(|_, (at, _)| now.saturating_duration_since(*at) < ttl);
            if self.entries.len() >= self.cap {
                self.entries.clear();
            }
        }
        self.entries.insert(path, (now, value));
    }

    pub fn invalidate(&mut self, path: &Path) {
        self.entries.remove(path);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn labels() {
        assert_eq!(
            provider_label("OneDrive-Personal"),
            ("OneDrive".into(), Some("Personal".into()))
        );
        assert_eq!(
            provider_label("GoogleDrive-me@example.com"),
            ("Google Drive".into(), Some("me@example.com".into()))
        );
        assert_eq!(provider_label("Box"), ("Box".into(), None));
        assert_eq!(
            provider_label("Dropbox-Team-Name"),
            ("Dropbox".into(), Some("Team-Name".into()))
        );
    }

    #[test]
    fn order_and_duplicates() {
        let home = Path::new("/Users/me");
        let list = locations_from_scan(
            home,
            true,
            &names(&[
                "OneDrive-Personal",
                "Dropbox",
                "box-x",
                ".hidden",
                "OneDrive-Contoso",
                "GoogleDrive-me@example.com",
            ]),
            true,
        );
        let labels: Vec<_> = list.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "iCloud Drive",
                "box",
                "Dropbox",
                "Google Drive",
                "OneDrive — Contoso",
                "OneDrive — Personal",
            ]
        );
        assert_eq!(
            list[0].path,
            Path::new("/Users/me/Library/Mobile Documents/com~apple~CloudDocs")
        );
        assert_eq!(
            list[2].path,
            Path::new("/Users/me/Library/CloudStorage/Dropbox")
        );
        // A store labelled Dropbox exists, so ~/Dropbox isn't added.
        assert!(list.iter().all(|l| l.kind != CloudKind::LegacyDropbox));
    }

    #[test]
    fn legacy_dropbox_only_without_a_store() {
        let home = Path::new("/Users/me");
        let list = locations_from_scan(home, false, &[], true);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].label, "Dropbox");
        assert_eq!(list[0].path, Path::new("/Users/me/Dropbox"));
        assert!(locations_from_scan(home, false, &[], false).is_empty());
    }

    #[test]
    fn cloud_roots() {
        let home = Path::new("/Users/me");
        let icloud = cloud_root(
            Path::new("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a/b.txt"),
            home,
        )
        .unwrap();
        assert_eq!(icloud.kind, CloudKind::ICloud);
        assert_eq!(icloud.provider, "iCloud Drive");
        assert_eq!(
            icloud.root,
            Path::new("/Users/me/Library/Mobile Documents/com~apple~CloudDocs")
        );
        let fp = cloud_root(
            Path::new("/Users/me/Library/CloudStorage/GoogleDrive-me@x.com/My Drive"),
            home,
        )
        .unwrap();
        assert_eq!(fp.kind, CloudKind::FileProvider);
        assert_eq!(fp.provider, "Google Drive");
        assert_eq!(
            fp.root,
            Path::new("/Users/me/Library/CloudStorage/GoogleDrive-me@x.com")
        );
        assert!(cloud_root(Path::new("/Users/me/Library/CloudStorage"), home).is_none());
        assert!(cloud_root(Path::new("/Users/me/Dropbox/x"), home).is_none());
        assert!(!is_cloud_path(Path::new("/Users/me/Documents"), home));
    }

    #[test]
    fn local_files_are_not_dataless() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(!is_dataless(&file).unwrap());
        assert!(is_dataless(&dir.path().join("missing")).is_err());
        assert_eq!(
            collect_files(dir.path(), Collect::Downloaded, 10),
            vec![file.clone()]
        );
        assert!(collect_files(dir.path(), Collect::OnlineOnly, 10).is_empty());
        assert_eq!(collect_files(&file, Collect::Downloaded, 10), vec![file]);
    }

    #[test]
    fn collect_respects_the_cap_and_skips_hidden() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        for name in ["a", "b", "sub/c", ".hidden"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        assert_eq!(collect_files(dir.path(), Collect::Downloaded, 10).len(), 3);
        assert_eq!(collect_files(dir.path(), Collect::Downloaded, 2).len(), 2);
    }

    #[test]
    fn status_cache_expires_and_caps() {
        let start = Instant::now();
        let mut cache = StatusCache::new(Duration::from_secs(3), 2);
        cache.insert("/a".into(), true, start);
        assert_eq!(cache.get(Path::new("/a"), start), Some(true));
        assert_eq!(
            cache.get(Path::new("/a"), start + Duration::from_secs(4)),
            None
        );
        cache.insert("/b".into(), false, start + Duration::from_secs(1));
        // Full: "/a" has expired by now and is dropped first.
        let later = start + Duration::from_secs(3);
        cache.insert("/c".into(), true, later);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(Path::new("/b"), later), Some(false));
        // Full of fresh entries: everything goes.
        cache.insert("/d".into(), true, later);
        assert_eq!(cache.len(), 1);
        cache.invalidate(Path::new("/d"));
        assert!(cache.is_empty());
    }
}
