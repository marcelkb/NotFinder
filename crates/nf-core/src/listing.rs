//! Reading a local folder into [`Entry`] values.
//!
//! Everything here blocks. Call it from a background executor, never from
//! the UI thread.

use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;

use crate::entry::Entry;
use crate::kind;

/// Why a folder could not be listed, in user-facing terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListError {
    /// Unix permissions don't allow reading the folder (EACCES).
    PermissionDenied,
    /// A macOS privacy protection blocks the folder (EPERM): Desktop,
    /// Documents, Downloads, iCloud Drive, volumes, or Full Disk Access
    /// areas. See [`crate::privacy`] for what to switch on.
    BlockedByPrivacy,
    NotFound,
    NotADirectory,
    Other(String),
}

impl ListError {
    pub fn from_io(err: &io::Error) -> Self {
        if crate::ops::sys::blocked_by_privacy(err) {
            return ListError::BlockedByPrivacy;
        }
        match err.kind() {
            io::ErrorKind::PermissionDenied => ListError::PermissionDenied,
            io::ErrorKind::NotFound => ListError::NotFound,
            io::ErrorKind::NotADirectory => ListError::NotADirectory,
            _ => ListError::Other(err.to_string()),
        }
    }

    /// A short headline for the error state of a listing.
    pub fn title(&self) -> &'static str {
        match self {
            ListError::PermissionDenied => "No Permission",
            ListError::BlockedByPrivacy => "macOS Blocked Access",
            ListError::NotFound => "Folder Not Found",
            ListError::NotADirectory => "Not a Folder",
            ListError::Other(_) => "Can't Open Folder",
        }
    }

    /// A readable explanation mentioning the folder by name.
    pub fn message(&self, folder: &str) -> String {
        match self {
            ListError::PermissionDenied => format!(
                "You don't have permission to see the contents of “{folder}”. \
                 Its owner can change that in Get Info › Sharing & Permissions."
            ),
            ListError::BlockedByPrivacy => format!(
                "macOS doesn't let NotFinder see the contents of “{folder}” yet. \
                 Allow it in System Settings › Privacy & Security."
            ),
            ListError::NotFound => {
                format!("“{folder}” can't be found. It may have been moved, renamed or deleted.")
            }
            ListError::NotADirectory => format!("“{folder}” is not a folder."),
            ListError::Other(detail) => format!("“{folder}” can't be opened: {detail}"),
        }
    }
}

/// A listing holds at most this many entries; the rest is cut off.
pub const MAX_ENTRIES: usize = 500_000;

/// List the items of `dir`. Hidden items are included; the UI filters them.
pub fn list_dir(dir: &Path) -> Result<Vec<Entry>, ListError> {
    let read = fs::read_dir(dir).map_err(|e| ListError::from_io(&e))?;
    let raw: Vec<(PathBuf, String)> = read
        .filter_map(|res| res.ok())
        .take(MAX_ENTRIES)
        .map(|de| (de.path(), de.file_name().to_string_lossy().into_owned()))
        .collect();

    let kinds = KindInterner::default();
    let entries = raw
        .into_par_iter()
        .filter_map(|(path, name)| {
            let meta = fs::symlink_metadata(&path).ok()?;
            Some(build_entry(path, name, &meta, &kinds))
        })
        .collect();
    Ok(entries)
}

/// The cheap first pass (spec 12 "Reading a folder"): names and whether
/// each entry is a folder, from the directory entry type. Symlinks are
/// resolved with one stat. Sizes and dates are left empty (shown as `--`)
/// until [`list_dir`] fills them in.
pub fn list_names(dir: &Path) -> Result<Vec<Entry>, ListError> {
    let read = fs::read_dir(dir).map_err(|e| ListError::from_io(&e))?;
    let kinds = KindInterner::default();
    let entries = read
        .filter_map(|res| res.ok())
        .take(MAX_ENTRIES)
        .map(|de| {
            let name = de.file_name().to_string_lossy().into_owned();
            let path = de.path();
            let file_type = de.file_type().ok();
            let is_symlink = file_type.is_some_and(|t| t.is_symlink());
            let is_dir = if is_symlink {
                path.is_dir()
            } else {
                file_type.is_some_and(|t| t.is_dir())
            };
            let is_package = is_dir && crate::package::is_package_dir(&path, &name);
            Entry {
                is_hidden: name.starts_with('.'),
                has_custom_icon: false,
                size: None,
                modified: None,
                created: None,
                last_opened: None,
                mode: 0,
                kind: kinds.get(&name, is_dir, is_package),
                media: None,
                is_dir,
                is_symlink,
                is_package,
                name,
                path,
            }
        })
        .collect();
    Ok(entries)
}

/// Read a single item (for example to refresh one row or to resolve a path
/// typed by the user).
pub fn stat_entry(path: &Path) -> io::Result<Entry> {
    let meta = fs::symlink_metadata(path)?;
    let name = crate::entry::display_name(path);
    Ok(build_entry(
        path.to_path_buf(),
        name,
        &meta,
        &KindInterner::default(),
    ))
}

fn build_entry(path: PathBuf, name: String, meta: &Metadata, kinds: &KindInterner) -> Entry {
    let is_symlink = meta.file_type().is_symlink();
    // Follow links to learn whether they lead to a folder. Broken links are
    // shown as plain files.
    let target_meta = if is_symlink {
        fs::metadata(&path).ok()
    } else {
        None
    };
    let effective = target_meta.as_ref().unwrap_or(meta);
    let is_dir = effective.is_dir();
    let is_package = is_dir && crate::package::is_package_dir(&path, &name);
    let mode = unix_mode(effective);
    let kind = kinds.get(&name, is_dir, is_package);

    Entry {
        is_hidden: name.starts_with('.') || has_hidden_flag(meta),
        has_custom_icon: has_custom_icon(&path),
        size: if is_dir { None } else { Some(effective.len()) },
        modified: effective.modified().ok(),
        created: effective.created().ok(),
        last_opened: None,
        mode,
        is_dir,
        is_symlink,
        is_package,
        kind,
        media: None,
        name,
        path,
    }
}

#[cfg(unix)]
fn unix_mode(meta: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn unix_mode(_meta: &Metadata) -> u32 {
    0
}

#[cfg(target_os = "macos")]
fn has_hidden_flag(meta: &Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const UF_HIDDEN: u32 = 0x8000;
    meta.st_flags() & UF_HIDDEN != 0
}

#[cfg(not(target_os = "macos"))]
fn has_hidden_flag(_meta: &Metadata) -> bool {
    false
}

/// Check the FinderInfo extended attribute for the `kHasCustomIcon` flag.
#[cfg(target_os = "macos")]
pub fn has_custom_icon(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    const K_HAS_CUSTOM_ICON: u16 = 0x0400;
    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let name = c"com.apple.FinderInfo";
    let mut buf = [0u8; 32];
    // SAFETY: both strings are NUL-terminated and `buf` is 32 writable bytes.
    let n = unsafe {
        libc::getxattr(
            cpath.as_ptr(),
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    n >= 10 && u16::from_be_bytes([buf[8], buf[9]]) & K_HAS_CUSTOM_ICON != 0
}

#[cfg(not(target_os = "macos"))]
pub fn has_custom_icon(_path: &Path) -> bool {
    false
}

/// Shares one `Arc<str>` per distinct kind so 100,000 entries don't hold
/// 100,000 copies of "PNG image".
#[derive(Default)]
struct KindInterner {
    map: std::sync::Mutex<HashMap<String, Arc<str>>>,
}

impl KindInterner {
    fn get(&self, name: &str, is_dir: bool, is_package: bool) -> Arc<str> {
        let label = kind::describe(name, is_dir, is_package);
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(label)
            .or_insert_with_key(|k| Arc::from(k.as_str()))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_files_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        fs::write(dir.path().join(".hidden"), b"").unwrap();
        fs::create_dir(dir.path().join("Sub")).unwrap();
        fs::create_dir(dir.path().join("Tool.app")).unwrap();

        let mut entries = list_dir(dir.path()).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec![".hidden", "Sub", "Tool.app", "a.txt"]);

        let hidden = &entries[0];
        assert!(hidden.is_hidden);
        let sub = &entries[1];
        assert!(sub.is_dir && !sub.is_package && sub.size.is_none());
        assert_eq!(&*sub.kind, "Directory");
        let app = &entries[2];
        assert!(app.is_dir && app.is_package);
        assert_eq!(&*app.kind, "Application");
        let txt = &entries[3];
        assert_eq!(txt.size, Some(5));
        assert_eq!(&*txt.kind, "Text Document");
        assert!(txt.modified.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_to_folders_are_navigable() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("broken")).unwrap();
        let entries = list_dir(dir.path()).unwrap();
        let link = entries.iter().find(|e| e.name == "link").unwrap();
        assert!(link.is_symlink && link.is_dir);
        let broken = entries.iter().find(|e| e.name == "broken").unwrap();
        assert!(broken.is_symlink && !broken.is_dir);
    }

    #[test]
    fn cheap_pass_has_names_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        fs::create_dir(dir.path().join("Sub")).unwrap();
        let mut entries = list_names(dir.path()).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_dir && entries[0].name == "Sub");
        assert!(!entries[1].is_dir && entries[1].size.is_none() && entries[1].modified.is_none());
    }

    #[test]
    fn packages_are_files_in_both_passes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("Tool.app/Contents")).unwrap();
        fs::create_dir(dir.path().join("Notes.rtfd")).unwrap();
        fs::write(dir.path().join("Notes.rtfd/TXT.rtf"), b"{}").unwrap();
        fs::create_dir(dir.path().join("release.v2")).unwrap();
        fs::create_dir(dir.path().join("Plain")).unwrap();
        fs::write(dir.path().join("a.txt"), b"x").unwrap();
        for entries in [
            list_names(dir.path()).unwrap(),
            list_dir(dir.path()).unwrap(),
        ] {
            let get = |name: &str| entries.iter().find(|e| e.name == name).unwrap();
            assert!(get("Tool.app").is_package && !get("Tool.app").is_navigable_dir());
            assert_eq!(&*get("Tool.app").kind, "Application");
            assert!(get("Notes.rtfd").is_package);
            assert!(get("release.v2").is_navigable_dir());
            assert!(get("Plain").is_navigable_dir());
            assert!(!get("a.txt").is_dir && !get("a.txt").is_package);
        }
    }

    #[test]
    fn errors_are_classified() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert_eq!(list_dir(&missing).unwrap_err(), ListError::NotFound);
        let file = dir.path().join("file");
        fs::write(&file, b"").unwrap();
        assert_eq!(list_dir(&file).unwrap_err(), ListError::NotADirectory);
    }

    #[test]
    fn error_messages_mention_the_folder() {
        let msg = ListError::PermissionDenied.message("Secret");
        assert!(msg.contains("“Secret”"));
        assert!(msg.contains("permission"));
        assert_eq!(ListError::NotFound.title(), "Folder Not Found");
    }

    #[test]
    fn kinds_are_shared() {
        let interner = KindInterner::default();
        let a = interner.get("a.png", false, false);
        let b = interner.get("b.png", false, false);
        assert!(Arc::ptr_eq(&a, &b));
    }
}
