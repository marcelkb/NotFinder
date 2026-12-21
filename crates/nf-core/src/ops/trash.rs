//! Moving items to the Trash behind a trait, so the engine and undo can be
//! tested without the real Trash. The app implements [`Trash`] with
//! NSFileManager (`nf_macos::trash`).

use std::io;
use std::path::{Path, PathBuf};

pub trait Trash: Sync {
    /// Move `path` to the Trash. Returns where it landed, if known.
    fn trash(&self, path: &Path) -> io::Result<Option<PathBuf>>;
}

/// A "Trash" that is just a folder: items are moved into it under free
/// names. Used by tests.
pub struct FolderTrash(pub PathBuf);

impl Trash for FolderTrash {
    fn trash(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
            .to_string_lossy()
            .into_owned();
        for candidate in super::naming::whole_candidates(&name) {
            let to = self.0.join(&candidate);
            match super::sys::rename_excl_any(path, &to) {
                Ok(()) => return Ok(Some(to)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}
