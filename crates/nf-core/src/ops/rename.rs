//! Renaming (spec 20 "Inline rename", "Batch rename"): live validation,
//! exclusive renames (case-only changes through a hidden temporary name),
//! and two-phase batch renames so swaps and cycles work.

use std::io;
use std::path::{Path, PathBuf};

use super::naming;
use super::sys;

/// Longest name APFS and HFS+ accept, in UTF-8 bytes.
pub const MAX_NAME_BYTES: usize = 255;

/// Why a typed name can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Slash,
    Colon,
    Reserved,
    TooLong,
    Taken,
}

impl NameProblem {
    pub fn message(self) -> &'static str {
        match self {
            NameProblem::Slash => "Names can't contain “/”",
            NameProblem::Colon => "Names can't contain “:”",
            NameProblem::Reserved => "This name is reserved",
            NameProblem::TooLong => "The name is too long",
            NameProblem::Taken => "Another item already has this name",
        }
    }
}

fn same_ignoring_case(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether a folder's volume tells names apart by case. APFS and HFS+
/// don't by default; a volume formatted case-sensitive does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameCase {
    #[default]
    Insensitive,
    Sensitive,
}

impl NameCase {
    /// How the volume of `folder` compares names. Blocking (one system
    /// call); unknown counts as insensitive, the stricter check.
    pub fn of_folder(folder: &Path) -> NameCase {
        if sys::case_sensitive(folder) {
            NameCase::Sensitive
        } else {
            NameCase::Insensitive
        }
    }

    /// True if `a` and `b` name the same item in such a folder.
    pub fn same(self, a: &str, b: &str) -> bool {
        match self {
            NameCase::Insensitive => same_ignoring_case(a, b),
            NameCase::Sensitive => a == b,
        }
    }
}

/// Check a new name for an item called `old` among `siblings` (the other
/// names in the folder; `old` may be among them), compared as the folder's
/// volume compares names. The name is trimmed of surrounding whitespace
/// first. An empty name is fine here (it cancels).
pub fn validate<'a>(
    new: &str,
    old: &str,
    siblings: impl IntoIterator<Item = &'a str>,
    case: NameCase,
) -> Result<(), NameProblem> {
    let new = new.trim();
    if new.is_empty() {
        return Ok(());
    }
    if new.contains('/') {
        return Err(NameProblem::Slash);
    }
    if new.contains(':') {
        return Err(NameProblem::Colon);
    }
    if new == "." || new == ".." {
        return Err(NameProblem::Reserved);
    }
    if new.len() > MAX_NAME_BYTES {
        return Err(NameProblem::TooLong);
    }
    if case.same(new, old) {
        return Ok(()); // Its own name (or, ignoring case, a case-only change).
    }
    if siblings.into_iter().any(|s| s != old && case.same(s, new)) {
        return Err(NameProblem::Taken);
    }
    Ok(())
}

/// Something worth knowing about a usable name before it is committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameHint {
    /// The new name begins with a dot, so the item will be hidden.
    Hidden,
}

impl NameHint {
    pub fn message(self) -> &'static str {
        match self {
            NameHint::Hidden => "Names that begin with a dot are hidden",
        }
    }
}

/// A hint for renaming `old` to `new` (trimmed first), if any. Only a name
/// that becomes hidden gets one; an item that is hidden already doesn't.
pub fn hint(new: &str, old: &str) -> Option<NameHint> {
    let new = new.trim();
    let becomes_hidden = new.starts_with('.') && !old.starts_with('.');
    (becomes_hidden && new != "." && new != "..").then_some(NameHint::Hidden)
}

/// What Return does with the typed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Commit {
    /// Empty: close, keep the old name (Finder behaviour).
    Cancel,
    /// Same as before: close, nothing to do.
    Unchanged,
    Rename(String),
}

pub fn commit(text: &str, old: &str) -> Commit {
    let new = text.trim();
    if new.is_empty() {
        Commit::Cancel
    } else if new == old {
        Commit::Unchanged
    } else {
        Commit::Rename(new.to_string())
    }
}

/// Rename `path` to `new_name` in the same folder without ever replacing
/// anything. A case-only change goes through a hidden temporary name.
/// Returns the new path.
pub fn rename(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent folder"))?;
    let old_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let to = dir.join(new_name);
    if same_ignoring_case(&old_name, new_name) && old_name != new_name {
        let temp = dir.join(naming::temp_name());
        sys::rename_excl_any(path, &temp)?;
        if let Err(e) = sys::rename_excl_any(&temp, &to) {
            let _ = sys::rename_excl_any(&temp, path);
            return Err(e);
        }
        return Ok(to);
    }
    sys::rename_excl_any(path, &to)?;
    Ok(to)
}

#[derive(Debug, Default)]
pub struct BatchOutcome {
    /// (old path, new path) of every item that was renamed.
    pub renamed: Vec<(PathBuf, PathBuf)>,
    pub failures: Vec<String>,
}

/// Rename several items of one folder at once: first every item to a
/// hidden temporary name, then each to its new name (exclusive). An item
/// whose second step fails is put back under its old name.
pub fn rename_batch(pairs: &[(PathBuf, String)]) -> BatchOutcome {
    let mut out = BatchOutcome::default();
    let mut staged = Vec::new();
    for (path, new_name) in pairs {
        let Some(dir) = path.parent() else {
            continue;
        };
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy() == *new_name)
        {
            continue;
        }
        let temp = dir.join(naming::temp_name());
        match sys::rename_excl_any(path, &temp) {
            Ok(()) => staged.push((path.clone(), temp, dir.join(new_name))),
            Err(e) => out.failures.push(failure(path, &e)),
        }
    }
    for (old, temp, new) in staged {
        match sys::rename_excl_any(&temp, &new) {
            Ok(()) => out.renamed.push((old, new)),
            Err(e) => {
                out.failures.push(failure(&old, &e));
                if let Err(e) = sys::rename_excl_any(&temp, &old) {
                    out.failures.push(format!(
                        "“{}” was left as “{}”: {}",
                        crate::entry::display_name(&old),
                        crate::entry::display_name(&temp),
                        sys::reason(&e)
                    ));
                }
            }
        }
    }
    out
}

fn failure(path: &Path, err: &io::Error) -> String {
    format!(
        "Couldn't rename “{}”: {}",
        crate::entry::display_name(path),
        sys::reason_at(err, path)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn validation() {
        let siblings = ["a.txt", "B.txt", "readme"];
        let v = |new: &str, old: &str| {
            validate(new, old, siblings.iter().copied(), NameCase::Insensitive)
        };
        assert_eq!(v("x/y", "a.txt"), Err(NameProblem::Slash));
        assert_eq!(v("x:y", "a.txt"), Err(NameProblem::Colon));
        assert_eq!(v("..", "a.txt"), Err(NameProblem::Reserved));
        assert_eq!(v(&"x".repeat(256), "a.txt"), Err(NameProblem::TooLong));
        assert_eq!(v("b.TXT", "a.txt"), Err(NameProblem::Taken));
        assert_eq!(v("README", "readme"), Ok(()));
        assert_eq!(v("  new.txt ", "a.txt"), Ok(()));
        assert_eq!(v("", "a.txt"), Ok(()));
        assert_eq!(v("é".repeat(127).as_str(), "a.txt"), Ok(()));
        assert_eq!(
            v("é".repeat(128).as_str(), "a.txt"),
            Err(NameProblem::TooLong)
        );
    }

    #[test]
    fn case_sensitive_folders_compare_names_exactly() {
        let siblings = ["a.txt", "B.txt"];
        let v = |new: &str, old: &str| {
            validate(new, old, siblings.iter().copied(), NameCase::Sensitive)
        };
        assert_eq!(v("A.txt", "c.txt"), Ok(()));
        assert_eq!(v("a.txt", "c.txt"), Err(NameProblem::Taken));
        assert_eq!(v("b.txt", "B.txt"), Ok(()));
        assert_eq!(v("A.txt", "a.txt"), Ok(()));
        assert_eq!(v("B.txt", "b.txt"), Err(NameProblem::Taken));
    }

    #[test]
    fn a_leading_dot_hides_the_item() {
        assert_eq!(hint(".env", "env"), Some(NameHint::Hidden));
        assert_eq!(hint("  .env ", "env"), Some(NameHint::Hidden));
        assert_eq!(hint(".env2", ".env"), None);
        assert_eq!(hint("env", ".env"), None);
        assert_eq!(hint("a.txt", "b.txt"), None);
        assert_eq!(hint("..", "a"), None);
        assert_eq!(hint("", "a"), None);
    }

    #[test]
    fn commits() {
        assert_eq!(commit("  ", "a"), Commit::Cancel);
        assert_eq!(commit("a", "a"), Commit::Unchanged);
        assert_eq!(commit(" b ", "a"), Commit::Rename("b".into()));
    }

    #[test]
    fn renames_are_exclusive_and_handle_case() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("readme"), dir.path().join("other"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert!(rename(&a, "other").is_err());
        let upper = rename(&a, "README").unwrap();
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"README".to_string()), "{names:?}");
        assert_eq!(fs::read_to_string(upper).unwrap(), "a");
    }

    #[test]
    fn batch_swaps_work() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "was a").unwrap();
        fs::write(&b, "was b").unwrap();
        let out = rename_batch(&[(a.clone(), "b".into()), (b.clone(), "a".into())]);
        assert!(out.failures.is_empty());
        assert_eq!(out.renamed.len(), 2);
        assert_eq!(fs::read_to_string(&a).unwrap(), "was b");
        assert_eq!(fs::read_to_string(&b).unwrap(), "was a");
    }

    #[test]
    fn batch_failures_put_items_back() {
        let dir = tempfile::tempdir().unwrap();
        let (a, c) = (dir.path().join("a"), dir.path().join("c"));
        fs::write(&a, "a").unwrap();
        fs::write(&c, "c").unwrap();
        let out = rename_batch(&[(a.clone(), "c".into())]);
        assert_eq!(out.failures.len(), 1);
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        assert_eq!(fs::read_to_string(&c).unwrap(), "c");
    }
}
