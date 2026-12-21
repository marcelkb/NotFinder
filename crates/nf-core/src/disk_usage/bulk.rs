//! Reading one folder with type, sizes, dates and flags of every entry in
//! as few system calls as the platform allows (`getattrlistbulk(2)` on
//! macOS). This is what makes scanning a whole disk take seconds, not
//! minutes. The reading itself is in `crate::sys`.

use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjKind {
    File,
    Dir,
    Symlink,
    /// Sockets, pipes, devices.
    Other,
}

/// One entry of a folder.
#[derive(Clone, Debug)]
pub struct BulkEntry {
    pub name: String,
    pub kind: ObjKind,
    /// Bytes allocated on disk (all forks); 0 for folders.
    pub allocated: u64,
    /// The length of a file's data (what `ls -l` shows); 0 for folders.
    pub length: u64,
    /// Modification time, seconds since 1970.
    pub modified: i64,
    /// Last access (what Get Info calls "Last opened"), seconds since 1970.
    pub accessed: i64,
    /// Flagged hidden (`UF_HIDDEN` on macOS; hidden or system on Windows).
    pub hidden: bool,
    /// A cloud placeholder whose contents aren't on this computer.
    pub dataless: bool,
    pub device: u32,
    pub file_id: u64,
    /// Hard links to a file (1 for most files).
    pub link_count: u32,
    /// A folder something else is mounted on (or an automounter trigger):
    /// a scan doesn't go there.
    pub is_mount: bool,
}

/// Append the entries of folder `path` to `out`.
pub fn read_dir(path: &Path, out: &mut Vec<BulkEntry>) -> io::Result<()> {
    crate::sys::read_dir_bulk(path, out)
}
