//! Opening files and showing them in Explorer.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, Result};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Open `path` with its default app (a folder in Explorer).
pub fn open_path(path: &Path) -> Result<()> {
    let verb = wide("open".as_ref());
    let file = wide(path.as_os_str());
    // SAFETY: valid NUL-terminated strings; null for the window, the
    // parameters and the working folder.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(anyhow!("couldn't open {}", path.display()))
    }
}

/// Show `paths` in Explorer: the first one selected in its folder
/// (Explorer selects one item per window).
pub fn reveal_in_finder(paths: &[PathBuf]) {
    let Some(first) = paths.first() else {
        return;
    };
    // `/select,` wants the path right after the comma, quoted as a whole.
    let argument = format!("/select,\"{}\"", first.display());
    if let Err(e) = Command::new("explorer").raw_arg(argument).spawn() {
        log::warn!("can't show {} in Explorer: {e}", first.display());
    }
}

/// No Windows app is chosen as "the" default by NotFinder.
pub fn default_app(_path: &Path) -> Option<PathBuf> {
    None
}

/// Windows has no Archive Utility.
pub fn is_archive_utility(_app: &Path) -> bool {
    false
}

/// Windows has no packages: every folder opens as a folder.
pub fn is_package(_path: &Path) -> bool {
    false
}
