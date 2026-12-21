//! Mac-side helpers for transfers: temporary names, exclusive renames,
//! measuring a download while it grows, keep-both placement.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::names::keep_both_name;

/// A measurement of a growing download stops counting after this many
/// items (a progress estimate, not an inventory).
const MEASURE_CAP: usize = 20_000;

/// A hidden, unused name in `dir` for an item being downloaded.
pub fn temp_path(dir: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".nf-download-{}-{n}", std::process::id()))
}

/// Rename `from` to `to`, failing with `AlreadyExists` instead of
/// replacing anything.
pub fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    nf_core::sys::rename_excl(from, to)
}

/// Move `from` into `dir` as `name`, or as "name 2", "name 3", … when that
/// is taken. Never replaces anything. Returns the final path.
pub fn place_keep_both(from: &Path, dir: &Path, name: &str, is_dir: bool) -> io::Result<PathBuf> {
    loop {
        let free = keep_both_name(name, is_dir, |n| dir.join(n).symlink_metadata().is_ok());
        let to = dir.join(&free);
        match rename_exclusive(from, &to) {
            Ok(()) => return Ok(to),
            // Taken in the meantime: pick the next free name.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Bytes under `path` so far (a file's length, or a folder's files added
/// up). Missing paths count as 0.
pub fn measure(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0;
    let mut seen = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            seen += 1;
            if seen > MEASURE_CAP {
                return total;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(_) => total += entry.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    total
}

/// Remove a leftover partial download (file or folder).
pub fn remove_partial(path: &Path) {
    let result = match path.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    };
    if let Err(e) = result {
        log::warn!("can't remove partial download {}: {e}", path.display());
    }
}

/// A local folder's content, relative to it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LocalTree {
    /// Files in name order with their sizes.
    pub files: Vec<(PathBuf, u64)>,
    /// Subfolders, parents first.
    pub dirs: Vec<PathBuf>,
}

/// Everything under a local folder. Symlinks are skipped, as sftp does.
pub fn local_tree(root: &Path) -> io::Result<LocalTree> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let mut entries: Vec<_> =
            std::fs::read_dir(root.join(&rel))?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        let mut subdirs = Vec::new();
        for entry in entries {
            let child = rel.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(child.clone());
                subdirs.push(child);
            } else if kind.is_file() {
                files.push((child, entry.metadata()?.len()));
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    Ok(LocalTree { files, dirs })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_rename_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let err = rename_exclusive(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
    }

    #[test]
    fn keep_both_placement() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("photo.jpg"), "old").unwrap();
        let tmp = temp_path(dir.path());
        std::fs::write(&tmp, "new").unwrap();
        let placed = place_keep_both(&tmp, dir.path(), "photo.jpg", false).unwrap();
        assert_eq!(placed, dir.path().join("photo 2.jpg"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("photo.jpg")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_to_string(placed).unwrap(), "new");
        assert!(!tmp.exists());
    }

    #[test]
    // A link's size is its target's length on unix only.
    #[cfg(unix)]
    fn measures_and_walks_trees() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("b/c")).unwrap();
        std::fs::write(root.join("a.txt"), "12345").unwrap();
        std::fs::write(root.join("b/c/d.bin"), vec![0u8; 300]).unwrap();
        std::os::unix::fs::symlink("/etc", root.join("link")).unwrap();
        assert_eq!(measure(&root), 305 + 4); // the link itself counts as its length
        assert_eq!(measure(&root.join("a.txt")), 5);
        assert_eq!(measure(&root.join("missing")), 0);
        let LocalTree { files, dirs } = local_tree(&root).unwrap();
        assert_eq!(
            files,
            vec![
                (PathBuf::from("a.txt"), 5),
                (PathBuf::from("b/c/d.bin"), 300)
            ]
        );
        assert_eq!(dirs, vec![PathBuf::from("b"), PathBuf::from("b/c")]);
        remove_partial(&root);
        assert!(!root.exists());
    }
}
