//! Where Windows keeps the Trash, the Recycle Bin: on every local drive
//! `<drive>\$Recycle.Bin\<user SID>\` holds a `$R…` item for everything
//! deleted, next to a `$I…` record with the original path and the
//! deletion date (same suffix).

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::entry::Entry;

/// The folder on each drive that holds every user's bin.
const BIN: &str = "$Recycle.Bin";
/// Explorer's own file in bin folders; not something the user deleted.
const EXPLORER_FILE: &str = "desktop.ini";

/// The current user's SID as text (`S-1-5-21-…`), which names the user's
/// folder in every drive's bin.
pub fn user_sid() -> Option<String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle of this process and a valid out-parameter.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let sid = sid_of_token(token);
    // SAFETY: the token handle came from OpenProcessToken.
    unsafe { CloseHandle(token) };
    sid
}

fn sid_of_token(token: HANDLE) -> Option<String> {
    let mut needed = 0u32;
    // SAFETY: asking for the size only (null buffer of length 0).
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
    // u64 elements keep the buffer aligned for TOKEN_USER.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: a buffer of at least `needed` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: GetTokenInformation filled the buffer with a TOKEN_USER.
    let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
    let mut text = std::ptr::null_mut();
    // SAFETY: a valid SID from the token; the string is freed below.
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: `text` is a NUL-terminated wide string from the call above.
    let sid = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    };
    // SAFETY: allocated by ConvertSidToStringSidW with LocalAlloc.
    unsafe { LocalFree(text.cast()) };
    Some(sid)
}

/// The deletion date (FILETIME) and original path in a `$I…` record.
/// Version 1 (Vista to 8.1) keeps a fixed 260-character path, version 2
/// (Windows 10 on) its length first.
fn parse_info(bytes: &[u8]) -> Option<(u64, PathBuf)> {
    let number = |at: usize| -> Option<u64> {
        Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
    };
    let (version, deleted) = (number(0)?, number(16)?);
    let path_bytes = match version {
        1 => bytes.get(24..24 + 520)?,
        2 => {
            let chars = u32::from_le_bytes(bytes.get(24..28)?.try_into().ok()?) as usize;
            bytes.get(28..28 + chars * 2)?
        }
        _ => return None,
    };
    let units: Vec<u16> = path_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    Some((deleted, PathBuf::from(OsString::from_wide(&units))))
}

/// Where `original` (just deleted from the drive at `root`) is in the bin:
/// the `$R…` item of the newest `$I…` record naming it. `None` when the
/// bin can't be read; the deletion itself still happened.
pub fn recycled_location(root: &Path, original: &Path) -> Option<PathBuf> {
    let folder = root.join(BIN).join(user_sid()?);
    let wanted = original.to_string_lossy().to_lowercase();
    let mut newest: Option<(u64, String)> = None;
    for entry in std::fs::read_dir(&folder).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(suffix) = name.strip_prefix("$I") else {
            continue;
        };
        let Some((deleted, path)) = std::fs::read(entry.path())
            .ok()
            .and_then(|bytes| parse_info(&bytes))
        else {
            continue;
        };
        let newer = newest.as_ref().is_none_or(|(when, _)| deleted > *when);
        if path.to_string_lossy().to_lowercase() == wanted && newer {
            newest = Some((deleted, suffix.to_string()));
        }
    }
    newest.map(|(_, suffix)| folder.join(format!("$R{suffix}")))
}

/// Whether `path` is a user's bin folder: `<drive>\$Recycle.Bin\S-1-…`.
/// Decided from the path alone; `_home` plays no part on Windows.
pub fn is_trash_folder(path: &Path, _home: &Path) -> bool {
    let mut components = path.components();
    let (Some(Component::Prefix(_)), Some(Component::RootDir)) =
        (components.next(), components.next())
    else {
        return false;
    };
    let rest: Vec<_> = components.collect();
    match rest.as_slice() {
        [Component::Normal(bin), Component::Normal(user)] => {
            bin.eq_ignore_ascii_case(BIN) && user.to_string_lossy().starts_with("S-1-")
        }
        _ => false,
    }
}

/// This user's bin on the system drive, then on every other local drive.
pub fn current_folders() -> Vec<PathBuf> {
    let Some(sid) = user_sid() else {
        log::warn!("can't read the user's SID: no Recycle Bin to list");
        return Vec::new();
    };
    std::iter::once(super::volumes::system_drive())
        .chain(super::local_drives())
        .map(|drive| drive.join(BIN).join(&sid))
        .collect()
}

/// Turn a bin folder's raw listing into what the user deleted: the `$R…`
/// items under their original names (from their `$I…` records), without
/// the records themselves and Explorer's `desktop.ini`.
pub fn tidy_trash_entries(entries: &mut Vec<Entry>) {
    entries.retain(|entry| {
        !entry.name.starts_with("$I") && !entry.name.eq_ignore_ascii_case(EXPLORER_FILE)
    });
    for entry in entries.iter_mut() {
        if let Some(name) = original_name(&entry.path) {
            entry.name = name;
        }
    }
}

/// The name `item` (a `$R…` item) had before it was deleted.
fn original_name(item: &Path) -> Option<String> {
    let suffix = item.file_name()?.to_str()?.strip_prefix("$R")?;
    let record = item.with_file_name(format!("$I{suffix}"));
    let (_, original) = parse_info(&std::fs::read(record).ok()?)?;
    Some(original.file_name()?.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(version: u64, path: &str, deleted: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(version.to_le_bytes());
        bytes.extend(1234u64.to_le_bytes());
        bytes.extend(deleted.to_le_bytes());
        let mut units: Vec<u16> = path.encode_utf16().collect();
        units.push(0);
        if version == 2 {
            bytes.extend((units.len() as u32).to_le_bytes());
        } else {
            units.resize(260, 0);
        }
        bytes.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        bytes
    }

    // ===== Core behavior =====

    #[test]
    fn records_of_both_versions_give_date_and_path() {
        let path = r"C:\Users\me\Documents\Notes ä.txt";
        for version in [1, 2] {
            let (deleted, read) = parse_info(&record(version, path, 99)).unwrap();
            assert_eq!(deleted, 99);
            assert_eq!(read, Path::new(path));
        }
    }

    #[test]
    fn the_users_sid_is_found() {
        assert!(user_sid().unwrap().starts_with("S-1-5-"));
    }

    #[test]
    fn bin_items_are_listed_under_their_original_names() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path();
        std::fs::write(bin.join("$RAB12.txt"), "x").unwrap();
        std::fs::write(
            bin.join("$IAB12.txt"),
            record(2, r"C:\Users\me\Notes.txt", 5),
        )
        .unwrap();
        std::fs::create_dir(bin.join("$RCD34")).unwrap();
        std::fs::write(bin.join("desktop.ini"), "x").unwrap();
        let items = crate::trash::list(&[bin.to_path_buf()]).unwrap();
        let mut names: Vec<_> = items.iter().map(|e| e.name.as_str()).collect();
        names.sort();
        // A $R item without its record keeps its own name.
        assert_eq!(names, ["$RCD34", "Notes.txt"]);
    }

    #[test]
    fn bin_folders_are_recognised() {
        let home = Path::new(r"C:\Users\me");
        assert!(is_trash_folder(
            Path::new(r"C:\$Recycle.Bin\S-1-5-21-1"),
            home
        ));
        assert!(is_trash_folder(
            Path::new(r"D:\$RECYCLE.BIN\S-1-5-21-1"),
            home
        ));
        assert!(!is_trash_folder(Path::new(r"C:\$Recycle.Bin"), home));
        assert!(!is_trash_folder(
            Path::new(r"C:\old\$Recycle.Bin\S-1-5"),
            home
        ));
        assert!(!is_trash_folder(Path::new(r"C:\$Recycle.Bin\notes"), home));
        assert!(crate::trash::is_in_trash(
            Path::new(r"C:\$Recycle.Bin\S-1-5-21-1\$RAB12.txt"),
            home
        ));
    }

    // ===== Coverage =====

    #[test]
    fn short_or_unknown_records_are_ignored() {
        assert_eq!(parse_info(&[]), None);
        assert_eq!(parse_info(&record(3, "x", 1)), None);
        assert_eq!(parse_info(&record(2, "x", 1)[..30]), None);
    }
}
