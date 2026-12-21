//! The clipboard: files as `CF_HDROP` (what Explorer copies and pastes),
//! text as `CF_UNICODETEXT`.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

/// `DROPEFFECT_COPY` in the "Preferred DropEffect" format: paste copies.
const DROP_EFFECT_COPY: u32 = 1;

/// The clipboard, open for as long as this lives. Owned by a hidden
/// message-only window: opened without an owner, Windows refuses
/// `SetClipboardData`.
struct Clipboard {
    window: HWND,
}

impl Clipboard {
    fn open() -> Option<Clipboard> {
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        // SAFETY: a system class name, no title, HWND_MESSAGE as parent;
        // the window is destroyed in `drop`.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return None;
        }
        // SAFETY: a window this thread owns.
        if unsafe { OpenClipboard(window) } == 0 {
            // SAFETY: created above.
            unsafe { DestroyWindow(window) };
            return None;
        }
        Some(Clipboard { window })
    }

    /// Put `bytes` on the clipboard as `format` (after [`Self::empty`]).
    fn put(&self, format: u32, bytes: &[u8]) -> bool {
        // SAFETY: a fresh movable block of the right size, filled while
        // locked; the clipboard owns it once SetClipboardData succeeds.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if block.is_null() {
                return false;
            }
            let target = GlobalLock(block) as *mut u8;
            if target.is_null() {
                GlobalFree(block);
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
            GlobalUnlock(block);
            if SetClipboardData(format, block as HANDLE).is_null() {
                GlobalFree(block);
                return false;
            }
        }
        true
    }

    fn empty(&self) -> bool {
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() != 0 }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened in `open`; the window was created there.
        unsafe {
            CloseClipboard();
            DestroyWindow(self.window);
        }
    }
}

/// Changes whenever anything (any app) writes the clipboard.
pub fn change_count() -> isize {
    // SAFETY: no preconditions.
    unsafe { GetClipboardSequenceNumber() as isize }
}

fn as_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// A `DROPFILES` header followed by the paths, each NUL-terminated, and a
/// closing NUL: the `CF_HDROP` layout.
fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: std::mem::size_of::<DROPFILES>() as u32,
        pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };
    // SAFETY: DROPFILES is a plain C struct; viewing it as bytes is sound.
    let mut bytes = unsafe {
        std::slice::from_raw_parts(
            &header as *const DROPFILES as *const u8,
            std::mem::size_of::<DROPFILES>(),
        )
    }
    .to_vec();
    let mut units: Vec<u16> = Vec::new();
    for path in paths {
        units.extend(path.as_os_str().encode_wide());
        units.push(0);
    }
    units.push(0);
    bytes.extend(as_bytes(&units));
    bytes
}

/// Put `paths` on the clipboard for pasting (here or in Explorer, as a
/// copy). Returns the clipboard's [`change_count`] afterwards.
pub fn write_files(paths: &[PathBuf]) -> isize {
    if let Some(clipboard) = Clipboard::open() {
        let effect_name: Vec<u16> = "Preferred DropEffect".encode_utf16().chain([0]).collect();
        // SAFETY: a valid NUL-terminated name.
        let effect = unsafe { RegisterClipboardFormatW(effect_name.as_ptr()) };
        let written = clipboard.empty()
            && clipboard.put(u32::from(CF_HDROP), &drop_files(paths))
            && clipboard.put(effect, &DROP_EFFECT_COPY.to_le_bytes());
        if !written {
            log::warn!("couldn't put {} files on the clipboard", paths.len());
        }
    }
    change_count()
}

/// Put `text` on the clipboard.
pub fn write_text(text: &str) {
    let Some(clipboard) = Clipboard::open() else {
        return;
    };
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    if !(clipboard.empty() && clipboard.put(u32::from(CF_UNICODETEXT), &as_bytes(&units))) {
        log::warn!("couldn't put text on the clipboard");
    }
}

/// The files on the clipboard (copied here or in Explorer), if any.
pub fn read_files() -> Vec<PathBuf> {
    // SAFETY: no preconditions.
    if unsafe { IsClipboardFormatAvailable(u32::from(CF_HDROP)) } == 0 {
        return Vec::new();
    }
    let Some(_clipboard) = Clipboard::open() else {
        return Vec::new();
    };
    // SAFETY: the clipboard is open and holds CF_HDROP; the handle stays
    // the clipboard's and is only read while it is open.
    unsafe {
        let drop = GetClipboardData(u32::from(CF_HDROP)) as HDROP;
        if drop.is_null() {
            return Vec::new();
        }
        let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
        (0..count)
            .filter_map(|index| {
                let len = DragQueryFileW(drop, index, std::ptr::null_mut(), 0);
                let mut buffer = vec![0u16; len as usize + 1];
                let read = DragQueryFileW(drop, index, buffer.as_mut_ptr(), len + 1);
                (read > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..read as usize])))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ===== Core behavior =====

    #[test]
    fn files_go_onto_the_clipboard_and_come_back() {
        let paths = vec![PathBuf::from(r"C:\a b\one.txt"), PathBuf::from(r"D:\two ä")];
        let before = change_count();
        let after = write_files(&paths);
        assert_ne!(before, after);
        assert_eq!(read_files(), paths);
        write_text("plain");
        assert!(read_files().is_empty());
    }

    // ===== Coverage =====

    #[test]
    fn the_file_list_ends_with_two_nuls() {
        let bytes = drop_files(&[PathBuf::from("a")]);
        let tail = &bytes[std::mem::size_of::<DROPFILES>()..];
        assert_eq!(tail, [b'a', 0, 0, 0, 0, 0]);
    }
}
