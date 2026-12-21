//! The macOS archive tools: `ditto` (Finder-compatible zips), `zip`,
//! `zipinfo` and `tar`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::ops::archive::ArchiveKind;

/// Zip `item` (with its own name as the top folder) into `archive`.
pub fn zip_one(item: &Path, archive: &Path) -> Command {
    let mut command = Command::new("/usr/bin/ditto");
    command
        .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
        .arg(item)
        .arg(archive);
    command
}

/// Zip `items`, all in folder `dir`, into `archive`.
pub fn zip_many(dir: &Path, items: &[PathBuf], archive: &Path) -> Command {
    let mut command = Command::new("/usr/bin/zip");
    command.current_dir(dir).args(zip_args(archive, dir, items));
    command
}

/// Unpack `archive` of `kind` into folder `into`.
pub fn unpack(kind: ArchiveKind, archive: &Path, into: &Path) -> Command {
    match kind {
        ArchiveKind::Zip => {
            let mut ditto = Command::new("/usr/bin/ditto");
            ditto.args(["-x", "-k"]).arg(archive).arg(into);
            ditto
        }
        ArchiveKind::Tar => {
            let mut tar = Command::new("/usr/bin/tar");
            tar.arg("-xf").arg(archive).arg("-C").arg(into);
            tar
        }
    }
}

/// List the names in `archive`, one per line.
pub fn list_contents(kind: crate::archive::ArchiveKind, archive: &Path) -> Command {
    let mut command = match kind {
        crate::archive::ArchiveKind::Zip => {
            let mut zipinfo = Command::new("/usr/bin/zipinfo");
            zipinfo.arg("-1");
            zipinfo
        }
        crate::archive::ArchiveKind::Tar => {
            let mut tar = Command::new("/usr/bin/tar");
            tar.arg("-tf");
            tar
        }
    };
    command.arg(archive);
    command
}

/// The arguments for archiving several items with `zip`, relative to
/// `base`: recursive, quiet, symlinks stored as links, and the names after
/// an end-of-options marker so `-m` or `--` are archived literally.
fn zip_args(archive: &Path, base: &Path, items: &[PathBuf]) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["-r".into(), "-q".into(), "-y".into()];
    args.push(archive.as_os_str().to_owned());
    args.push("--".into());
    for item in items {
        let rel = item.strip_prefix(base).unwrap_or(item);
        args.push(rel.as_os_str().to_owned());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_names_come_after_the_marker() {
        let args = zip_args(
            Path::new("/d/.stage"),
            Path::new("/d"),
            &[PathBuf::from("/d/-m"), PathBuf::from("/d/b")],
        );
        let args: Vec<_> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-r", "-q", "-y", "/d/.stage", "--", "-m", "b"]);
    }
}
