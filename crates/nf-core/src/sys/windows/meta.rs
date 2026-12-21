//! File attributes, modes and owners as Windows keeps them.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM,
    FILE_FLAG_OPEN_REPARSE_POINT,
};

/// Attributes that hide an item in Explorer.
pub(super) const HIDING: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
/// Attributes of a cloud placeholder (OneDrive "online-only"): reading
/// its data downloads it.
pub(super) const PLACEHOLDER: u32 =
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE;

/// Flagged hidden (the hidden or the system attribute). Dot names are the
/// caller's business.
pub fn hidden_meta(meta: &Metadata) -> bool {
    meta.file_attributes() & HIDING != 0
}

/// An online-only cloud placeholder: its contents are not on disk.
pub fn dataless_meta(meta: &Metadata) -> bool {
    meta.file_attributes() & PLACEHOLDER != 0
}

/// A unix-style mode made up from the item's type and its read-only
/// attribute, so Get Info and the listing show something meaningful.
pub fn mode(meta: &Metadata) -> u32 {
    let file_type = meta.file_type();
    let (kind, bits) = if file_type.is_symlink() {
        (0o120_000, 0o777)
    } else if file_type.is_dir() {
        (0o040_000, 0o755)
    } else {
        (0o100_000, 0o644)
    };
    let read_only = meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0;
    kind | if read_only { bits & !0o222 } else { bits }
}

/// Owner and group ids: Windows has none in this sense.
pub fn owner_ids(_meta: &Metadata) -> (u32, u32) {
    (0, 0)
}

/// The id of the user running NotFinder: Windows has none in this sense.
pub fn user_id() -> u32 {
    0
}

/// No owner names on Windows (Get Info shows read-only instead).
pub fn user_name(_uid: u32) -> Option<String> {
    None
}

/// No group names on Windows.
pub fn group_name(_gid: u32) -> Option<String> {
    None
}

/// A path from raw bytes (UTF-8 on Windows).
pub fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

/// Open a file for reading without following a link at `path`.
pub fn open_no_follow(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Nothing to do: Windows doesn't keep a hashed file's data at the expense
/// of everything else the way macOS does.
pub fn read_past_cache(_file: &File) {}

/// Custom folder icons (desktop.ini) are not shown yet.
pub fn has_custom_icon(_path: &Path) -> bool {
    false
}
