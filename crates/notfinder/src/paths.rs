//! Where NotFinder keeps its files: `NotFinder/` in the system's folder for
//! app settings (`~/Library/Application Support` on macOS, `%APPDATA%` on
//! Windows).
//!
//! Set `NOTFINDER_SUPPORT_DIR` to use another folder (handy for testing).

use std::path::PathBuf;

/// The support folder. It is created lazily by whoever writes to it.
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NOTFINDER_SUPPORT_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    nf_core::places::app_data_dir().join("NotFinder")
}

pub fn prefs_file() -> PathBuf {
    support_dir().join("prefs.json")
}

pub fn theme_file() -> PathBuf {
    support_dir().join("theme.json")
}

pub fn keymap_file() -> PathBuf {
    support_dir().join("keymap.json")
}

#[allow(dead_code)] // used by session restore (spec 11)
pub fn session_file() -> PathBuf {
    support_dir().join("session.json")
}

/// Write `contents` to `path` atomically (temp file + rename), creating the
/// folder if needed. Blocks: call it from a background task.
pub fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

/// Read and parse a JSON file. A missing file gives `None`; a broken one is
/// logged and also gives `None`, so callers fall back to their defaults.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("can't read {}: {e}; using defaults", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(e) => {
            log::warn!("broken {}: {e}; using defaults", path.display());
            None
        }
    }
}
