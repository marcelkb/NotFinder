//! Reading a folder for Disk Usage and Find Duplicates. `std::fs::read_dir`
//! is already a bulk read on Windows: `FindNextFileW` returns each entry's
//! attributes, size and dates, so `DirEntry::metadata` costs no extra call.
//! Only the hard-link count isn't in it: each file is opened once for it.

use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use super::files::hard_links;
use super::meta::{HIDING, PLACEHOLDER};
use super::unix_stamp;
use crate::disk_usage::bulk::{BulkEntry, ObjKind};

/// Allocation is counted in clusters of this size: the bulk read has the
/// data length only (the real allocated size would cost a call per file).
const CLUSTER: u64 = 4096;

/// Append the entries of folder `path` to `out`. Links and junctions are
/// `Symlink`, so a scan never follows them. Files carry their volume,
/// index and link count, so a hard-linked file counts once; cloud
/// placeholders are not opened (one name each, as far as the scan knows).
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
        let (device, file_id, link_count) = if kind == ObjKind::File && !dataless {
            hard_links(&entry.path())
                .map(|l| (l.volume, l.index, l.count))
                .unwrap_or((0, 0, 1))
        } else {
            (0, 0, 1)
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
            device,
            file_id,
            link_count,
            is_mount: false,
        });
    }
    Ok(())
}
