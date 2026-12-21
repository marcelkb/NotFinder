//! The Recycle Bin on disk: `<drive>\$Recycle.Bin\<user SID>\` holds a
//! `$R…` item for everything deleted, next to a `$I…` record with the
//! original path and the deletion date (same suffix).

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The current user's SID as text (`S-1-5-21-…`), which names the user's
/// folder in every drive's bin.
pub(crate) fn user_sid() -> Option<String> {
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
pub(crate) fn parse_info(bytes: &[u8]) -> Option<(u64, PathBuf)> {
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
pub(crate) fn recycled_location(root: &Path, original: &Path) -> Option<PathBuf> {
    let folder = root.join("$Recycle.Bin").join(user_sid()?);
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

    // ===== Coverage =====

    #[test]
    fn short_or_unknown_records_are_ignored() {
        assert_eq!(parse_info(&[]), None);
        assert_eq!(parse_info(&record(3, "x", 1)), None);
        assert_eq!(parse_info(&record(2, "x", 1)[..30]), None);
    }
}
