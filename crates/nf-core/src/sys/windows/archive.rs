//! The Windows archive tool: `tar.exe` (bsdtar, part of Windows since
//! Windows 10 1803), which writes zip files and reads zip and tar alike.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::ops::archive::ArchiveKind;

/// `tar.exe` from the system folder, run without a console window.
fn tar() -> Command {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut command = Command::new(Path::new(&system_root).join(r"System32\tar.exe"));
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Zip `item` (with its own name as the top folder) into `archive`.
pub fn zip_one(item: &Path, archive: &Path) -> Command {
    let dir = item.parent().unwrap_or(Path::new("."));
    zip_many(dir, &[item.to_path_buf()], archive)
}

/// Zip `items`, all in folder `dir`, into `archive`: links are stored as
/// links, and the names come after `--` so `-m` is archived literally.
pub fn zip_many(dir: &Path, items: &[PathBuf], archive: &Path) -> Command {
    let mut command = tar();
    command
        .args(["--format", "zip", "-c", "-f"])
        .arg(archive)
        .arg("-C")
        .arg(dir)
        .arg("--");
    for item in items {
        command.arg(item.strip_prefix(dir).unwrap_or(item));
    }
    command
}

/// Unpack `archive` (zip or tar, tar.exe tells them apart) into `into`.
pub fn unpack(_kind: ArchiveKind, archive: &Path, into: &Path) -> Command {
    let mut command = tar();
    command.arg("-x").arg("-f").arg(archive).arg("-C").arg(into);
    command
}

/// List the names in `archive`, one per line.
pub fn list_contents(_kind: crate::archive::ArchiveKind, archive: &Path) -> Command {
    let mut command = tar();
    command.arg("-t").arg("-f").arg(archive);
    command
}
