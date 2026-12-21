//! Where macOS keeps the home folder and its standard places.

use std::path::{Path, PathBuf};

use crate::places::StandardPlace;

/// The user's home folder (`$HOME`, falling back to `/`).
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Where apps keep their settings: `~/Library/Application Support`.
pub fn app_data_dir() -> PathBuf {
    home_dir().join("Library/Application Support")
}

/// What the Movies place is called.
pub const MOVIES_LABEL: &str = "Movies";

/// Every standard place exists on macOS: the folders in `home` are named
/// like the place, Applications and Utilities are at the top of the disk.
pub fn place_path(place: StandardPlace, home: &Path) -> Option<PathBuf> {
    Some(match place {
        StandardPlace::Home => home.to_path_buf(),
        StandardPlace::Applications => PathBuf::from("/Applications"),
        StandardPlace::Utilities => PathBuf::from("/Applications/Utilities"),
        other => home.join(other.label()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_paths() {
        let home = Path::new("/Users/me");
        let path = |place: StandardPlace| place.path_in(home).unwrap();
        assert_eq!(path(StandardPlace::Home), PathBuf::from("/Users/me"));
        assert_eq!(
            path(StandardPlace::Downloads),
            PathBuf::from("/Users/me/Downloads")
        );
        assert_eq!(
            path(StandardPlace::Movies),
            PathBuf::from("/Users/me/Movies")
        );
        assert_eq!(
            path(StandardPlace::Applications),
            PathBuf::from("/Applications")
        );
        assert_eq!(
            path(StandardPlace::Utilities),
            PathBuf::from("/Applications/Utilities")
        );
    }
}
