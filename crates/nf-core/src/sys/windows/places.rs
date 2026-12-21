//! Where Windows keeps the home folder and its standard places: asked
//! from the system (`SHGetKnownFolderPath`), because Documents, Pictures
//! and the others may be moved, to OneDrive for one.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_Videos, SHGetKnownFolderPath,
    KF_FLAG_DEFAULT,
};

use crate::places::StandardPlace;

/// Where a known folder is for the current user.
fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut text = std::ptr::null_mut();
    // SAFETY: a valid folder id, no token (the current user), a valid
    // out-parameter; the string is freed below whatever the result.
    let result = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut text)
    };
    let path = (result == 0 && !text.is_null()).then(|| {
        // SAFETY: on success `text` is a NUL-terminated wide string.
        unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(text, len)))
        }
    });
    // SAFETY: allocated by SHGetKnownFolderPath (null is allowed).
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

/// The user's profile folder (`C:\Users\<name>`).
pub fn home_dir() -> PathBuf {
    known_folder(&FOLDERID_Profile)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
}

/// Where apps keep their settings: the roaming AppData folder
/// (`%APPDATA%`).
pub fn app_data_dir() -> PathBuf {
    known_folder(&FOLDERID_RoamingAppData)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .unwrap_or_else(|| home_dir().join(r"AppData\Roaming"))
}

/// What the Movies place is called on Windows.
pub const MOVIES_LABEL: &str = "Videos";

/// The folder of `place`: where the system says it is when `home` is this
/// user's (it may have been moved), its usual place in `home` otherwise.
/// Windows has no Applications or Utilities folder.
pub fn place_path(place: StandardPlace, home: &Path) -> Option<PathBuf> {
    let (id, usual) = match place {
        StandardPlace::Home => return Some(home.to_path_buf()),
        StandardPlace::Desktop => (FOLDERID_Desktop, "Desktop"),
        StandardPlace::Documents => (FOLDERID_Documents, "Documents"),
        StandardPlace::Downloads => (FOLDERID_Downloads, "Downloads"),
        StandardPlace::Pictures => (FOLDERID_Pictures, "Pictures"),
        StandardPlace::Music => (FOLDERID_Music, "Music"),
        StandardPlace::Movies => (FOLDERID_Videos, "Videos"),
        StandardPlace::Applications | StandardPlace::Utilities => return None,
    };
    if home == home_dir() {
        if let Some(path) = known_folder(&id) {
            return Some(path);
        }
    }
    Some(home.join(usual))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ===== Core behavior =====

    #[test]
    fn the_users_folders_are_found() {
        let home = home_dir();
        assert!(home.is_dir(), "{home:?}");
        let documents = StandardPlace::Documents.path().unwrap();
        assert!(documents.is_absolute(), "{documents:?}");
        assert!(app_data_dir().is_dir(), "{:?}", app_data_dir());
    }

    #[test]
    fn places_in_another_home_use_their_usual_names() {
        let home = Path::new(r"D:\Users\me");
        let path = |place: StandardPlace| place.path_in(home);
        assert_eq!(path(StandardPlace::Home), Some(home.to_path_buf()));
        assert_eq!(path(StandardPlace::Movies), Some(home.join("Videos")));
        assert_eq!(path(StandardPlace::Applications), None);
        assert_eq!(path(StandardPlace::Utilities), None);
    }
}
