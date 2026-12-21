//! A constant-size digest of an item's whole tree, so undo can tell
//! whether something NotFinder created was changed since (spec 20 "Undo and
//! redo": undo never destroys user changes).

use std::hash::{Hash, Hasher};
use std::path::Path;

use super::sys;

/// Digest over every entry of a tree (relative path, identity, size,
/// modification and status-change time, type) plus totals. A tree that
/// couldn't be read completely is marked incomplete and never matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    digest: u64,
    entries: u64,
    bytes: u64,
    complete: bool,
}

impl Fingerprint {
    /// True if both fingerprints are complete and identical.
    pub fn matches(&self, other: &Fingerprint) -> bool {
        self.complete && other.complete && self == other
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }
}

/// Fingerprint `path` (not following symlinks).
pub fn fingerprint(path: &Path) -> Fingerprint {
    #[allow(deprecated)] // SipHasher: stable and unkeyed, fine for change detection
    let mut hasher = std::hash::SipHasher::new_with_keys(0x6e66_6f70, 0x7072_696e);
    let mut fp = Fingerprint {
        digest: 0,
        entries: 0,
        bytes: 0,
        complete: true,
    };
    visit(path, Path::new(""), &mut hasher, &mut fp);
    fp.digest = hasher.finish();
    fp
}

fn visit(path: &Path, rel: &Path, hasher: &mut impl Hasher, fp: &mut Fingerprint) {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            fp.complete = false;
            return;
        }
    };
    rel.hash(hasher);
    sys::identity_of(path, &meta).hash(hasher);
    meta.len().hash(hasher);
    sys::modified_stamp(&meta).hash(hasher);
    sys::changed_stamp(&meta).hash(hasher);
    meta.file_type().hash(hasher);
    fp.entries += 1;
    if meta.is_file() {
        fp.bytes += meta.len();
    }
    if !meta.is_dir() {
        return;
    }
    let mut names = Vec::new();
    match std::fs::read_dir(path) {
        Ok(children) => {
            for child in children {
                match child {
                    Ok(child) => names.push(child.file_name()),
                    Err(_) => fp.complete = false,
                }
            }
        }
        Err(_) => {
            fp.complete = false;
            return;
        }
    }
    names.sort();
    for name in names {
        visit(&path.join(&name), &rel.join(&name), hasher, fp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn unchanged_trees_match_and_edits_dont() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        fs::create_dir(&top).unwrap();
        fs::write(top.join("a"), "1").unwrap();
        let before = fingerprint(&top);
        assert!(before.matches(&fingerprint(&top)));
        fs::write(top.join("b"), "2").unwrap();
        assert!(!before.matches(&fingerprint(&top)));
        let again = fingerprint(&top);
        fs::write(top.join("a"), "edited").unwrap();
        assert!(!again.matches(&fingerprint(&top)));
    }

    #[test]
    fn missing_items_never_match() {
        let dir = tempfile::tempdir().unwrap();
        let fp = fingerprint(&dir.path().join("nope"));
        assert!(!fp.is_complete());
        assert!(!fp.matches(&fp));
    }
}
