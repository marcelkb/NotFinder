//! Listing the contents of zip and tar archives without extracting them
//! (docs/specs/32-preview-and-inspector.md §4.7), through the system's
//! tools (`sys::list_contents`).

use std::path::Path;
#[cfg(test)]
use std::process::Command;
use std::process::Stdio;

/// Which tool lists an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
}

const TAR_SUFFIXES: &[&str] = &[
    ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz", ".tbz2", ".tar.xz", ".txz",
];

/// The archive kind of a file name, by suffix (case-insensitive). A plain
/// `.gz`, `.bz2`, `.7z` or `.rar` is not listed.
pub fn archive_kind(name: &str) -> Option<ArchiveKind> {
    let lower = name.to_lowercase();
    if lower.ends_with(".zip") {
        Some(ArchiveKind::Zip)
    } else if TAR_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        Some(ArchiveKind::Tar)
    } else {
        None
    }
}

/// One item inside an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveItem {
    /// The path inside the archive, without a trailing slash.
    pub name: String,
    pub is_dir: bool,
}

/// The first entries of an archive and how many there are in total.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveListing {
    pub total: usize,
    pub items: Vec<ArchiveItem>,
}

/// Parse the tool's output: one path per line, folders end with `/`,
/// `__MACOSX/` entries are hidden. Keeps at most `cap` items.
pub fn parse_listing(output: &str, cap: usize) -> ArchiveListing {
    let mut listing = ArchiveListing::default();
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        let name = line.strip_prefix("./").unwrap_or(line);
        if name.is_empty() || name == "." || name.starts_with("__MACOSX/") || name == "__MACOSX" {
            continue;
        }
        listing.total += 1;
        if listing.items.len() < cap {
            let is_dir = name.ends_with('/');
            listing.items.push(ArchiveItem {
                name: name.trim_end_matches('/').to_string(),
                is_dir,
            });
        }
    }
    listing
}

/// List `path` with the system tool. Blocking: run it off the UI thread.
/// A tool that fails or prints nothing gives an empty listing.
pub fn list_archive(path: &Path, kind: ArchiveKind, cap: usize) -> ArchiveListing {
    let output = crate::sys::list_contents(kind, path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) => parse_listing(&String::from_utf8_lossy(&output.stdout), cap),
        Err(e) => {
            log::debug!("can't list archive {}: {e}", path.display());
            ArchiveListing::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_suffix() {
        assert_eq!(archive_kind("a.ZIP"), Some(ArchiveKind::Zip));
        assert_eq!(archive_kind("a.tar.gz"), Some(ArchiveKind::Tar));
        assert_eq!(archive_kind("a.tgz"), Some(ArchiveKind::Tar));
        assert_eq!(archive_kind("a.tbz2"), Some(ArchiveKind::Tar));
        assert_eq!(archive_kind("a.txz"), Some(ArchiveKind::Tar));
        assert_eq!(archive_kind("a.gz"), None);
        assert_eq!(archive_kind("a.7z"), None);
        assert_eq!(archive_kind("a.rar"), None);
    }

    #[test]
    fn parses_and_caps() {
        let out = "docs/\ndocs/a.txt\n__MACOSX/\n__MACOSX/docs/._a.txt\nb.png\n./c\n";
        let listing = parse_listing(out, 2);
        assert_eq!(listing.total, 4);
        assert_eq!(
            listing.items,
            vec![
                ArchiveItem {
                    name: "docs".into(),
                    is_dir: true
                },
                ArchiveItem {
                    name: "docs/a.txt".into(),
                    is_dir: false
                },
            ]
        );
        assert_eq!(parse_listing("", 10), ArchiveListing::default());
    }

    #[test]
    fn lists_a_real_zip() {
        let dir = std::env::temp_dir().join(format!("nf-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("inner/a.txt"), b"a").unwrap();
        let zip = dir.join("t.zip");
        let status = Command::new("/usr/bin/zip")
            .current_dir(&dir)
            .args(["-qr", "t.zip", "inner"])
            .status();
        if status.is_ok_and(|s| s.success()) {
            let listing = list_archive(&zip, ArchiveKind::Zip, 300);
            assert_eq!(listing.total, 2);
            assert!(listing.items.iter().any(|i| i.name == "inner" && i.is_dir));
            let tar = list_archive(&zip, ArchiveKind::Tar, 300);
            assert_eq!(tar.total, 2, "bsdtar reads zip files too");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
