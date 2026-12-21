//! Finding the script actions in the Scripts folder (spec 26).
//!
//! A file counts when it is a regular file (links are followed) that the
//! user can execute. Skipped: dot-files, `README.md` in any case,
//! non-executables and folders. The header (`header.rs`) gives the name,
//! the type filters and the time limit. Blocking: call it off the UI
//! thread.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::filter::{self, Item, TypeFilter};
use super::header::{self, Limit};

/// How long a script may run when its header doesn't say.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The item menu shows at most this many scripts.
pub const MENU_LIMIT: usize = 12;

/// How much of each script is read to find its header.
const HEADER_BYTES: u64 = 16 * 1024;

/// More files than this in the folder are not looked at.
const MAX_FILES: usize = 1000;

/// One script action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub path: PathBuf,
    /// The menu label: `@notfinder.name`, else the file name without its
    /// extension.
    pub name: String,
    pub filters: Vec<TypeFilter>,
    pub limit: Limit,
}

impl Script {
    pub fn matches(&self, item: &Item) -> bool {
        filter::matches(&self.filters, item)
    }
}

/// What a look at the Scripts folder found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The folder exists.
    pub exists: bool,
    /// Sorted by name (case-insensitive), then by path.
    pub scripts: Vec<Script>,
    /// Why the folder couldn't be read, if it couldn't.
    pub error: Option<String>,
}

/// Look at the Scripts folder `dir`.
pub fn scan(dir: &Path) -> Scan {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Scan::default(),
        Err(e) => {
            return Scan {
                exists: dir.exists(),
                scripts: Vec::new(),
                error: Some(e.to_string()),
            }
        }
    };
    let mut scripts: Vec<Script> = read
        .filter_map(Result::ok)
        .take(MAX_FILES)
        .filter_map(|entry| load(&entry.path()))
        .collect();
    scripts.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    Scan {
        exists: true,
        scripts,
        error: None,
    }
}

/// The script at `path`, or `None` when the file doesn't count.
pub fn load(path: &Path) -> Option<Script> {
    let file_name = path.file_name()?.to_string_lossy().into_owned();
    if file_name.starts_with('.') || file_name.eq_ignore_ascii_case("readme.md") {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || !is_executable(path) {
        return None;
    }
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        file.take(HEADER_BYTES).read_to_end(&mut head).ok();
    }
    let header = header::parse(&String::from_utf8_lossy(&head));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(file_name);
    Some(Script {
        path: path.to_path_buf(),
        name: header.name.unwrap_or(stem),
        filters: filter::parse_list(header.types.as_deref()),
        limit: header.timeout.unwrap_or(Limit::After(DEFAULT_TIMEOUT)),
    })
}

/// Whether the current user may execute `path`.
fn is_executable(path: &Path) -> bool {
    nf_core::ops::sys::is_executable(path)
}

/// The scripts offered for the right-clicked `item`: those whose filters
/// match it, in name order, at most [`MENU_LIMIT`].
pub fn matching<'a>(scripts: &'a [Script], item: &Item) -> Vec<&'a Script> {
    scripts
        .iter()
        .filter(|s| s.matches(item))
        .take(MENU_LIMIT)
        .collect()
}

// The tests set Unix permissions; script actions are not offered on
// Windows yet.
#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::scripts::testdir::TestDir;

    fn write(dir: &Path, name: &str, body: &str, mode: u32) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn missing_folder_is_empty() {
        let dir = TestDir::new("scripts");
        let scan = scan(&dir.path().join("nope"));
        assert!(!scan.exists);
        assert!(scan.scripts.is_empty());
        assert_eq!(scan.error, None);
    }

    #[test]
    fn finds_executables_and_skips_the_rest() {
        let dir = TestDir::new("scripts");
        let d = dir.path();
        write(d, "zip it.sh", "#!/bin/sh\n", 0o755);
        write(
            d,
            "b.sh",
            "#!/bin/sh\n# @notfinder.name: apple\n# @notfinder.types: png\n",
            0o700,
        );
        write(d, "README.md", "#!/bin/sh\n", 0o755);
        write(d, "readme.MD", "#!/bin/sh\n", 0o755);
        write(d, ".hidden.sh", "#!/bin/sh\n", 0o755);
        write(d, "plain.txt", "not executable", 0o644);
        std::fs::create_dir(d.join("folder.sh")).unwrap();
        std::os::unix::fs::symlink(d.join("zip it.sh"), d.join("Linked")).unwrap();

        let scan = scan(d);
        assert!(scan.exists);
        let names: Vec<&str> = scan.scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["apple", "Linked", "zip it"]);
        let apple = &scan.scripts[0];
        assert_eq!(apple.filters, vec![TypeFilter::Extension("png".into())]);
        assert_eq!(apple.limit, Limit::After(DEFAULT_TIMEOUT));
        assert_eq!(scan.scripts[2].filters, vec![TypeFilter::Any]);
    }

    #[test]
    fn matching_filters_sorts_and_caps() {
        let dir = TestDir::new("scripts");
        for i in 0..15 {
            write(dir.path(), &format!("s{i:02}"), "#!/bin/sh\n", 0o755);
        }
        write(
            dir.path(),
            "folders only",
            "#!/bin/sh\n# @notfinder.types: folder\n",
            0o755,
        );
        let scan = scan(dir.path());
        let file = Item {
            name: "a.txt",
            is_dir: false,
        };
        let offered = matching(&scan.scripts, &file);
        assert_eq!(offered.len(), MENU_LIMIT);
        assert!(offered.iter().all(|s| s.name.starts_with('s')));
        let folder = Item {
            name: "Docs",
            is_dir: true,
        };
        assert_eq!(matching(&scan.scripts, &folder)[0].name, "folders only");
    }
}
