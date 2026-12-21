//! Comparing the walk's files (F29 "Searching"). Only files of the same
//! size can be the same, so files alone in their size are never read.
//! Within a size the SHA-256 of the first 16 KB splits most groups apart
//! cheaply; files that still match are hashed whole. Reading the whole file
//! bypasses the file cache (`F_NOCACHE`), so a search doesn't push out what
//! other apps keep there.
//!
//! A file that can't be read, or whose length changed since the walk, is
//! left out.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest as _, Sha256};

use super::sets::{DupFile, DuplicateSet};
use super::walk::Candidate;

/// Bytes hashed first.
pub(super) const HEAD: u64 = 16 * 1024;
/// Bytes read per call.
const CHUNK: usize = 1024 * 1024;

type Digest = [u8; 32];

thread_local! {
    static BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; CHUNK]);
}

/// Files of the same size, at least two per group, the largest size first.
pub(super) fn size_groups(files: Vec<Candidate>) -> Vec<Vec<Candidate>> {
    let mut by_len: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for file in files {
        by_len.entry(file.len).or_default().push(file);
    }
    let mut groups: Vec<Vec<Candidate>> = by_len.into_values().filter(|g| g.len() >= 2).collect();
    groups.sort_by_key(|g| std::cmp::Reverse(g[0].len));
    groups
}

/// The bytes a group's comparison accounts for in the progress.
pub(super) fn group_bytes(group: &[Candidate]) -> u64 {
    group.iter().map(|c| c.len).sum()
}

/// The sets of identical files in one size group. `progress` is told about
/// every file's bytes once its comparison is settled (read whole, or set
/// apart by its start); in total exactly [`group_bytes`].
pub(super) fn compare_group(
    group: Vec<Candidate>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u64) + Sync),
) -> Vec<DuplicateSet> {
    let len = group.first().map(|c| c.len).unwrap_or(0);
    let head = HEAD.min(len);
    let whole_at_once = len <= HEAD;
    let mut sets = Vec::new();
    let (heads, apart) = split_by(group, |c| hash_file(&c.path, head, whole_at_once, cancel));
    progress(apart);
    for same_start in heads {
        if whole_at_once {
            progress(group_bytes(&same_start));
            sets.push(make_set(same_start));
            continue;
        }
        // Whole reads count their own bytes, so what this split sets apart
        // is already counted.
        let (same, _) = split_by(same_start, |c| hash_whole(&c.path, len, cancel, progress));
        sets.extend(same.into_iter().map(make_set));
    }
    sets
}

/// Groups of at least two files with the same key; files without a key
/// (unreadable) or alone with theirs are left out. Returns the groups and
/// the bytes of the files left out.
fn split_by(
    files: Vec<Candidate>,
    mut key: impl FnMut(&Candidate) -> Option<Digest>,
) -> (Vec<Vec<Candidate>>, u64) {
    let mut groups: HashMap<Digest, Vec<Candidate>> = HashMap::new();
    let mut apart = 0u64;
    for file in files {
        match key(&file) {
            Some(digest) => groups.entry(digest).or_default().push(file),
            None => apart += file.len,
        }
    }
    let mut out = Vec::new();
    for group in groups.into_values() {
        if group.len() >= 2 {
            out.push(group);
        } else {
            apart += group_bytes(&group);
        }
    }
    (out, apart)
}

fn make_set(mut files: Vec<Candidate>) -> DuplicateSet {
    files.sort_by(|a, b| a.path.cmp(&b.path));
    DuplicateSet {
        len: files[0].len,
        files: files
            .into_iter()
            .map(|c| DupFile {
                path: c.path,
                modified: c.modified,
            })
            .collect(),
    }
}

fn open(path: &Path) -> io::Result<File> {
    crate::sys::open_no_follow(path)
}

/// SHA-256 of the first `limit` bytes; with `to_end`, the file must end
/// there (it is hashed whole).
fn hash_file(path: &Path, limit: u64, to_end: bool, cancel: &AtomicBool) -> Option<Digest> {
    let mut file = open(path).ok()?;
    hash_from(&mut file, limit, to_end, cancel, &|_| {})
}

/// SHA-256 of a whole file of `len` bytes, read past the file cache.
/// `progress` hears about the bytes read; when the hash fails it is also
/// told the bytes left unread, so the file counts in full either way.
fn hash_whole(
    path: &Path,
    len: u64,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u64) + Sync),
) -> Option<Digest> {
    let read = std::cell::Cell::new(0u64);
    let count = |n: u64| {
        read.set(read.get() + n);
        progress(n);
    };
    let digest = open(path).ok().and_then(|mut file| {
        crate::sys::read_past_cache(&file);
        hash_from(&mut file, len, true, cancel, &count)
    });
    if digest.is_none() {
        progress(len.saturating_sub(read.get()));
    }
    digest
}

fn hash_from(
    file: &mut File,
    limit: u64,
    to_end: bool,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Option<Digest> {
    let mut hasher = Sha256::new();
    let mut left = limit;
    let complete = BUFFER.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let want = buffer
                .len()
                .min(usize::try_from(left).unwrap_or(usize::MAX));
            match file.read(&mut buffer[..want]) {
                Ok(0) => return false, // Shorter than it was.
                Ok(n) => {
                    hasher.update(&buffer[..n]);
                    left -= n as u64;
                    progress(n as u64);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        if to_end {
            // Longer than it was: not the file the walk measured.
            let mut probe = [0u8; 1];
            loop {
                match file.read(&mut probe) {
                    Ok(0) => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    _ => return false,
                }
            }
        }
        true
    });
    complete.then(|| hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;

    fn candidate(path: &Path) -> Candidate {
        Candidate {
            path: path.to_path_buf(),
            len: fs::metadata(path).unwrap().len(),
            modified: 1,
        }
    }

    fn compare(files: &[PathBuf]) -> (Vec<Vec<String>>, u64) {
        let cancel = AtomicBool::new(false);
        let done = AtomicU64::new(0);
        let candidates: Vec<Candidate> = files.iter().map(|p| candidate(p)).collect();
        let mut out = Vec::new();
        let mut total = 0;
        for group in size_groups(candidates) {
            total += group_bytes(&group);
            for set in compare_group(group, &cancel, &|n| {
                done.fetch_add(n, Ordering::Relaxed);
            }) {
                out.push(
                    set.files
                        .iter()
                        .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
                        .collect(),
                );
            }
        }
        out.sort();
        assert_eq!(done.load(Ordering::Relaxed), total, "progress adds up");
        (out, total)
    }

    #[test]
    fn same_contents_make_a_set() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut other_end = data.clone();
        *other_end.last_mut().unwrap() ^= 1;
        let mut other_start = data.clone();
        other_start[0] ^= 1;
        let files = [
            ("a.bin", &data),
            ("b.bin", &data),
            ("c.bin", &data),
            ("end.bin", &other_end),
            ("start.bin", &other_start),
        ];
        let mut paths = Vec::new();
        for (name, bytes) in files {
            fs::write(root.join(name), bytes).unwrap();
            paths.push(root.join(name));
        }
        fs::write(root.join("alone.bin"), vec![3u8; 5000]).unwrap();
        paths.push(root.join("alone.bin"));
        let (sets, total) = compare(&paths);
        assert_eq!(sets, vec![vec!["a.bin", "b.bin", "c.bin"]]);
        assert_eq!(total, 5 * 200_000, "the lone size is never read");
    }

    #[test]
    fn small_files_are_hashed_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (name, byte) in [("x1", 1u8), ("x2", 1), ("y1", 2), ("y2", 2), ("z", 3)] {
            fs::write(root.join(name), vec![byte; 4000]).unwrap();
        }
        let paths: Vec<PathBuf> = ["x1", "x2", "y1", "y2", "z"]
            .iter()
            .map(|n| root.join(n))
            .collect();
        let (sets, _) = compare(&paths);
        assert_eq!(sets, vec![vec!["x1", "x2"], vec!["y1", "y2"]]);
    }

    #[test]
    fn vanished_and_changed_files_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let data = vec![9u8; 40_000];
        for name in ["a", "b", "c"] {
            fs::write(root.join(name), &data).unwrap();
        }
        let candidates: Vec<Candidate> = ["a", "b", "c"]
            .iter()
            .map(|n| candidate(&root.join(n)))
            .collect();
        fs::remove_file(root.join("b")).unwrap();
        let mut longer = data.clone();
        longer.push(9);
        fs::write(root.join("c"), &longer).unwrap();
        let cancel = AtomicBool::new(false);
        let done = AtomicU64::new(0);
        let sets = compare_group(candidates, &cancel, &|n| {
            done.fetch_add(n, Ordering::Relaxed);
        });
        assert!(sets.is_empty());
        assert_eq!(done.load(Ordering::Relaxed), 3 * 40_000);
    }

    #[test]
    fn digest_is_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc");
        fs::write(&path, b"abc").unwrap();
        let digest = hash_file(&path, 3, true, &AtomicBool::new(false)).unwrap();
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
