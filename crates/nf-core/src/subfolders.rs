//! Subfolder lists for the sidebar's folder trees (docs/specs/40 F01, the
//! waterfall tree of spec 13) and the "reveal the open folder" rule.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One subfolder (a folder, or a symlink to a folder; never a package).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subfolder {
    pub name: String,
    pub path: PathBuf,
    /// Dot folders and folders flagged hidden (`UF_HIDDEN`, e.g. ~/Library).
    pub hidden: bool,
}

/// The subfolders of `dir`, sorted case-insensitively (natural order).
/// Blocks on the file system: call it off the UI thread.
pub fn list_subfolders(dir: &Path) -> io::Result<Vec<Subfolder>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)?.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let is_dir = if file_type.is_symlink() {
            std::fs::metadata(&path).is_ok_and(|m| m.is_dir())
        } else {
            file_type.is_dir()
        };
        if !is_dir || is_package_name(&name) {
            continue;
        }
        let flagged_hidden =
            std::fs::symlink_metadata(&path).is_ok_and(|m| crate::sys::hidden_meta(&m));
        out.push(Subfolder {
            hidden: name.starts_with('.') || flagged_hidden,
            name,
            path,
        });
    }
    sort_subfolders(&mut out);
    Ok(out)
}

fn is_package_name(name: &str) -> bool {
    crate::entry::extension_of(name).is_some_and(|ext| crate::kind::is_package_extension(&ext))
}

pub fn sort_subfolders(list: &mut [Subfolder]) {
    list.sort_by(|a, b| crate::natural::natural_cmp(&a.name, &b.name));
}

/// The folder's modification time (changes when entries are added,
/// removed or renamed), or `None` if it is gone.
pub fn folder_mtime(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).ok()?.modified().ok()
}

/// The folders to expand under "This Mac" so that `path` becomes visible
/// (spec 40 F01): from the home folder down when `path` is inside home,
/// otherwise from the disk root down. `path` itself is not included.
pub fn reveal_chain(path: &Path, home: &Path) -> Vec<PathBuf> {
    let root = if home != Path::new("/") && path.starts_with(home) {
        home
    } else {
        Path::new("/")
    };
    if !path.starts_with(root) || path == root {
        return Vec::new();
    }
    let mut chain: Vec<PathBuf> = path
        .ancestors()
        .skip(1)
        .take_while(|a| a.starts_with(root))
        .map(Path::to_path_buf)
        .collect();
    chain.reverse();
    chain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_inside_home() {
        let home = Path::new("/Users/me");
        assert_eq!(
            reveal_chain(Path::new("/Users/me/a/b/c"), home),
            vec![
                PathBuf::from("/Users/me"),
                PathBuf::from("/Users/me/a"),
                PathBuf::from("/Users/me/a/b"),
            ]
        );
        assert!(reveal_chain(home, home).is_empty());
    }

    #[test]
    fn reveal_outside_home() {
        let home = Path::new("/Users/me");
        assert_eq!(
            reveal_chain(Path::new("/usr/local/bin"), home),
            vec![
                PathBuf::from("/"),
                PathBuf::from("/usr"),
                PathBuf::from("/usr/local"),
            ]
        );
        assert!(reveal_chain(Path::new("/"), home).is_empty());
        assert_eq!(
            reveal_chain(Path::new("/Users"), home),
            vec![PathBuf::from("/")]
        );
        // A sibling of home whose name starts the same is not inside it.
        assert_eq!(
            reveal_chain(Path::new("/Users/meow"), home),
            vec![PathBuf::from("/"), PathBuf::from("/Users")]
        );
    }

    #[test]
    fn lists_folders_and_folder_links_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::create_dir(root.join("A")).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::create_dir(root.join("Tool.app")).unwrap();
        std::fs::write(root.join("file.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(root.join("b"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("file.txt"), root.join("file-link")).unwrap();
        let list = list_subfolders(root).unwrap();
        let names: Vec<_> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec![".git", "A", "b", "link"]);
        assert!(list[0].hidden);
        assert!(!list[1].hidden);
        assert!(list_subfolders(&root.join("missing")).is_err());
        assert!(folder_mtime(root).is_some());
        assert!(folder_mtime(&root.join("missing")).is_none());
    }
}
