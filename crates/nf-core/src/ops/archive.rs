//! Compress and Extract Here (spec 20) with the system's archive tools
//! (`sys::zip_one`, `zip_many`, `unpack`). The archive or folder is built
//! under a hidden staging name and published exclusively, so nothing is
//! ever overwritten. Blocking; run in the background.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::naming;
use super::sys;

/// Archive formats Extract Here understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
}

/// Recognise an archive by suffix (longest first); returns its kind and
/// the name without the suffix (`proj.tar.gz` → `proj`).
pub fn archive_kind(name: &str) -> Option<(ArchiveKind, &str)> {
    const SUFFIXES: [(&str, ArchiveKind); 8] = [
        (".tar.gz", ArchiveKind::Tar),
        (".tar.bz2", ArchiveKind::Tar),
        (".tar.xz", ArchiveKind::Tar),
        (".tgz", ArchiveKind::Tar),
        (".tbz", ArchiveKind::Tar),
        (".txz", ArchiveKind::Tar),
        (".tar", ArchiveKind::Tar),
        (".zip", ArchiveKind::Zip),
    ];
    let lower = name.to_lowercase();
    SUFFIXES.iter().find_map(|(suffix, kind)| {
        (lower.ends_with(suffix) && lower.len() > suffix.len())
            .then(|| (*kind, &name[..name.len() - suffix.len()]))
    })
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|e| format!("couldn't start {:?}: {e}", command.get_program()))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let last = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("it failed")
        .trim()
        .to_string();
    Err(last)
}

fn publish(
    staging: &Path,
    dir: &Path,
    names: impl Iterator<Item = String>,
) -> Result<PathBuf, String> {
    for candidate in names {
        let to = dir.join(&candidate);
        match sys::rename_excl_any(staging, &to) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                let _ = sys::remove_tree(staging);
                return Err(sys::reason(&e));
            }
        }
    }
    let _ = sys::remove_tree(staging);
    Err("no free name".into())
}

/// Compress `items` (spec 20): one item → "<stem>.zip" beside it; several
/// → "Archive.zip" in the folder of the first one. Returns the archive's
/// path.
pub fn compress(items: &[PathBuf]) -> Result<PathBuf, String> {
    let first = items.first().ok_or("nothing to compress")?;
    let dir = first.parent().ok_or("no parent folder")?;
    let (base_name, staging) = if let [item] = items {
        let name = crate::entry::display_name(item);
        let (stem, _) = naming::split_name(&name, item.is_dir());
        let staging = dir.join(naming::staging_name(&format!("{stem}.zip")));
        run(&mut sys::zip_one(item, &staging))?;
        (format!("{stem}.zip"), staging)
    } else {
        let staging = dir.join(naming::staging_name("Archive.zip"));
        run(&mut sys::zip_many(dir, items, &staging))?;
        ("Archive.zip".to_string(), staging)
    };
    publish(&staging, dir, naming::candidates(&base_name, false))
}

/// Extract `archive` into a new folder named after it, beside it.
/// Returns the new folder's path.
pub fn extract(archive: &Path) -> Result<PathBuf, String> {
    let name = crate::entry::display_name(archive);
    let (kind, stem) = archive_kind(&name).ok_or("not a supported archive")?;
    let dir = archive.parent().ok_or("no parent folder")?;
    let staging = dir.join(naming::staging_name(stem));
    std::fs::create_dir(&staging).map_err(|e| sys::reason(&e))?;
    if let Err(e) = run(&mut sys::unpack(kind, archive, &staging)) {
        let _ = sys::remove_tree(&staging);
        return Err(e);
    }
    publish(&staging, dir, naming::whole_candidates(stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_archives() {
        assert_eq!(
            archive_kind("proj.tar.gz"),
            Some((ArchiveKind::Tar, "proj"))
        );
        assert_eq!(archive_kind("a.TGZ"), Some((ArchiveKind::Tar, "a")));
        assert_eq!(archive_kind("x.zip"), Some((ArchiveKind::Zip, "x")));
        assert_eq!(archive_kind(".zip"), None);
        assert_eq!(archive_kind("notes.txt"), None);
    }

    #[test]
    fn compress_and_extract_round_trip() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("proj");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.txt"), "alpha").unwrap();
        fs::write(folder.join("Grüße.txt"), "umlauts").unwrap();
        fs::write(dir.path().join("-m"), "not an option").unwrap();
        let zip = compress(std::slice::from_ref(&folder)).unwrap();
        assert_eq!(zip.file_name().unwrap(), "proj.zip");
        let again = compress(std::slice::from_ref(&folder)).unwrap();
        assert_eq!(again.file_name().unwrap(), "proj 2.zip");
        let out = extract(&zip).unwrap();
        assert_eq!(out.file_name().unwrap(), "proj 2");
        assert_eq!(fs::read_to_string(out.join("proj/a.txt")).unwrap(), "alpha");
        assert_eq!(
            fs::read_to_string(out.join("proj/Grüße.txt")).unwrap(),
            "umlauts"
        );
        let many = compress(&[folder.clone(), dir.path().join("-m")]).unwrap();
        assert_eq!(many.file_name().unwrap(), "Archive.zip");
        assert!(dir.path().join("-m").exists());
    }
}
