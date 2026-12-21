//! Mounted volumes: the boot volume plus everything in `/Volumes`.

use std::fs;
use std::path::{Path, PathBuf};

/// Name used for the boot volume when `/Volumes` has no link to `/`.
pub const DEFAULT_BOOT_NAME: &str = "Macintosh HD";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub name: String,
    /// Mount point (`/` for the boot volume).
    pub path: PathBuf,
    pub is_boot: bool,
}

/// One raw item found in `/Volumes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumesDirItem {
    pub name: String,
    /// The item is a symlink that resolves to `/` (the boot volume's alias).
    pub links_to_root: bool,
    /// The mount is flagged `nobrowse` (installer images, simulator
    /// runtimes, ...), which Finder hides too.
    pub no_browse: bool,
}

/// List mounted volumes. Blocks on the file system: call it off the UI thread.
pub fn list_volumes() -> Vec<Volume> {
    let root = Path::new("/Volumes");
    let items = match fs::read_dir(root) {
        Ok(read) => read
            .filter_map(|e| e.ok())
            .map(|e| {
                let path = e.path();
                let is_link = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
                let links_to_root = is_link
                    && fs::canonicalize(&path)
                        .map(|p| p == Path::new("/"))
                        .unwrap_or(false);
                let no_browse = !links_to_root && crate::sys::is_no_browse(&path);
                VolumesDirItem {
                    name: e.file_name().to_string_lossy().into_owned(),
                    links_to_root,
                    no_browse,
                }
            })
            .collect(),
        Err(err) => {
            log::warn!("can't read /Volumes: {err}");
            Vec::new()
        }
    };
    volumes_from_items(root, items)
}

/// Turn the items of `/Volumes` into the volume list: the boot volume first
/// (named after its alias if there is one), then the others sorted by name.
/// Hidden items are skipped.
pub fn volumes_from_items(volumes_dir: &Path, items: Vec<VolumesDirItem>) -> Vec<Volume> {
    let boot_name = items
        .iter()
        .find(|i| i.links_to_root)
        .map(|i| i.name.clone())
        .unwrap_or_else(|| DEFAULT_BOOT_NAME.to_string());
    let mut others: Vec<Volume> = items
        .into_iter()
        .filter(|i| !i.links_to_root && !i.no_browse && !i.name.starts_with('.'))
        .map(|i| Volume {
            path: volumes_dir.join(&i.name),
            name: i.name,
            is_boot: false,
        })
        .collect();
    others.sort_by(|a, b| crate::natural::natural_cmp(&a.name, &b.name));
    let mut all = vec![Volume {
        name: boot_name,
        path: PathBuf::from("/"),
        is_boot: true,
    }];
    all.extend(others);
    all
}

/// Whether the file system at `path` is local (internal or external disk,
/// disk image) rather than a network share, per `statfs`'s `MNT_LOCAL`.
/// A mount point that can't be stat'd counts as not local (spec 40 F11).
/// Blocks: call it off the UI thread.
pub fn is_local_mount(path: &Path) -> bool {
    crate::space::space_info(path).is_ok_and(|info| info.is_local)
}

/// Split a volume list into Devices (the boot volume and local mounts)
/// and Servers (network shares), keeping the order (spec 40 F11).
pub fn split_by_locality(
    volumes: Vec<Volume>,
    is_local: impl Fn(&Volume) -> bool,
) -> (Vec<Volume>, Vec<Volume>) {
    volumes
        .into_iter()
        .partition(|volume| volume.is_boot || is_local(volume))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, links_to_root: bool) -> VolumesDirItem {
        VolumesDirItem {
            name: name.to_string(),
            links_to_root,
            no_browse: false,
        }
    }

    #[test]
    fn boot_volume_first_named_after_its_alias() {
        let vols = volumes_from_items(
            Path::new("/Volumes"),
            vec![
                item("USB Stick", false),
                item("Work SSD", true),
                item(".timemachine", false),
                item("Backup", false),
            ],
        );
        let names: Vec<_> = vols.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, vec!["Work SSD", "Backup", "USB Stick"]);
        assert!(vols[0].is_boot);
        assert_eq!(vols[0].path, PathBuf::from("/"));
        assert_eq!(vols[1].path, PathBuf::from("/Volumes/Backup"));
    }

    #[test]
    fn no_browse_mounts_are_hidden() {
        let mut sim = item("iOS Simulator", false);
        sim.no_browse = true;
        let vols = volumes_from_items(Path::new("/Volumes"), vec![sim, item("USB", false)]);
        assert_eq!(vols.len(), 2);
        assert_eq!(vols[1].name, "USB");
    }

    #[test]
    fn split_devices_and_servers() {
        let vols = volumes_from_items(
            Path::new("/Volumes"),
            vec![
                item("Share", false),
                item("USB", false),
                item("Backup", false),
            ],
        );
        let (devices, servers) = split_by_locality(vols, |v| v.name != "Share");
        let names = |list: &[Volume]| list.iter().map(|v| v.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&devices), vec!["Macintosh HD", "Backup", "USB"]);
        assert_eq!(names(&servers), vec!["Share"]);
    }

    #[test]
    fn root_is_local_and_missing_is_not() {
        assert!(is_local_mount(Path::new("/")));
        assert!(!is_local_mount(Path::new("/Volumes/nf-does-not-exist")));
    }

    #[test]
    fn default_boot_name() {
        let vols = volumes_from_items(Path::new("/Volumes"), vec![]);
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].name, DEFAULT_BOOT_NAME);
    }
}
