//! Volume facts from `statfs`: free and total space, whether a volume is
//! local (Devices) or a network share (Servers), and whether a path is the
//! root of its volume.
//!
//! Every call touches the file system and can stall on a dead network share:
//! call these off the UI thread.

use std::path::PathBuf;

/// What `statfs` reports about the volume that holds a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceInfo {
    /// Total size of the volume in bytes.
    pub total: u64,
    /// Bytes available to the user (what `df` shows as "Avail").
    pub available: u64,
    /// The volume is local (internal or external disk, disk image) rather
    /// than a network share (`MNT_LOCAL`).
    pub is_local: bool,
    /// Read-only volume (`MNT_RDONLY`), such as the sealed system volume.
    pub read_only: bool,
    /// Where the volume is mounted (`/` for the boot volume).
    pub mount_point: PathBuf,
    /// File system type, such as `apfs`, `msdos`, `smbfs`.
    pub fs_type: String,
}

pub use crate::sys::{is_volume_root, local_drives, space_info};
