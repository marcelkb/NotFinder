//! Reading a folder for Disk Usage and Find Duplicates. `std::fs::read_dir`
//! is already a bulk read on Windows: `FindNextFileW` returns each entry's
//! attributes, size and dates, so `DirEntry::metadata` costs no extra call.

use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use super::meta::{HIDING, PLACEHOLDER};
use super::unix_stamp;
use crate::disk_usage::bulk::{BulkEntry, ObjKind};

/// Allocation is counted in clusters of this size: the bulk read has the
/// data length only (the real allocated size would cost a call per file).
const CLUSTER: u64 = 4096;

/// Append the entries of folder `path` to `out`. Links and junctions are
/// `Symlink`, so a scan never follows them. Hard links count once per
/// path (Windows reports no link count in bulk).
pub fn read_dir_bulk(path: &Path, out: &mut Vec<BulkEntry>) -> io::Result<()> {
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let file_type = meta.file_type();
        let kind = if file_type.is_symlink() {
            ObjKind::Symlink
        } else if file_type.is_dir() {
            ObjKind::Dir
        } else if file_type.is_file() {
            ObjKind::File
        } else {
            ObjKind::Other
        };
        let attributes = meta.file_attributes();
        let dataless = attributes & PLACEHOLDER != 0;
        let length = if kind == ObjKind::File { meta.len() } else { 0 };
        let allocated = if dataless {
            0
        } else {
            length.div_ceil(CLUSTER) * CLUSTER
        };
        out.push(BulkEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
            allocated,
            length,
            modified: unix_stamp(meta.last_write_time()).0,
            accessed: unix_stamp(meta.last_access_time()).0,
            hidden: attributes & HIDING != 0,
            dataless,
            device: 0,
            file_id: 0,
            link_count: 1,
            is_mount: false,
        });
    }
    Ok(())
}
