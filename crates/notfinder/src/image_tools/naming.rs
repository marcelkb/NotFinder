//! Free names for files the Quick Actions create (spec 26): "photo.pdf",
//! then "photo 2.pdf", "photo 3.pdf", … Results never overwrite: tools
//! write to a hidden temporary file in the same folder, which is then
//! renamed into the first free name with an exclusive rename, so a file
//! that appears in the meantime is never replaced.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Give up after this many taken names.
const MAX_ATTEMPTS: u32 = 10_000;

/// The `n`-th candidate name: "stem.ext" for 1, else "stem n.ext".
pub fn candidate(stem: &str, ext: &str, n: u32) -> String {
    let base = if n <= 1 {
        stem.to_string()
    } else {
        format!("{stem} {n}")
    };
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}

/// A hidden temporary path in `dir` for a tool to write to.
pub fn temp_path(dir: &Path, ext: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".nf-tmp-{}-{n}.{ext}", std::process::id()))
}

/// Move `tmp` into `dir` under the first free name for `stem` and `ext`.
/// On failure `tmp` is left in place (the caller removes it).
pub fn place(tmp: &Path, dir: &Path, stem: &str, ext: &str) -> io::Result<PathBuf> {
    for n in 1..=MAX_ATTEMPTS {
        let target = dir.join(candidate(stem, ext, n));
        match rename_exclusive(tmp, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name left",
    ))
}

/// Rename without replacing: `AlreadyExists` when `to` exists. Volumes
/// without exclusive renames fall back to check-then-rename.
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    nf_core::ops::sys::rename_excl(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripts::testdir::TestDir;

    #[test]
    fn candidates() {
        assert_eq!(candidate("photo", "pdf", 1), "photo.pdf");
        assert_eq!(candidate("photo", "pdf", 2), "photo 2.pdf");
        assert_eq!(
            candidate("Cat (no background)", "png", 3),
            "Cat (no background) 3.png"
        );
        assert_eq!(candidate("README", "", 2), "README 2");
    }

    #[test]
    fn places_into_the_first_free_name_without_overwriting() {
        let dir = TestDir::new("naming");
        let d = dir.path();
        std::fs::write(d.join("photo.pdf"), "old").unwrap();
        std::fs::write(d.join("photo 2.pdf"), "old 2").unwrap();
        let tmp = temp_path(d, "pdf");
        assert!(tmp.file_name().unwrap().to_string_lossy().starts_with('.'));
        std::fs::write(&tmp, "new").unwrap();
        let placed = place(&tmp, d, "photo", "pdf").unwrap();
        assert_eq!(placed, d.join("photo 3.pdf"));
        assert_eq!(std::fs::read_to_string(&placed).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(d.join("photo.pdf")).unwrap(), "old");
        assert!(!tmp.exists());
    }
}
