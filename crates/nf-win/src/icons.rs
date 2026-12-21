//! File icons from the Windows shell: the icon Explorer shows for a path or
//! a file type, taken from the system image list that fits the size asked
//! for.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;

pub use nf_core::desktop::IconPixels;
use nf_core::desktop::{GENERIC_DOCUMENT_ICON_PATH, GENERIC_FOLDER_ICON_PATH};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHGetImageList, SHFILEINFOW, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
    SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE, SHIL_SMALL,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

static SHELL_LOOKUP: Mutex<()> = Mutex::new(());

/// What the shell is asked about.
enum Item<'a> {
    /// A real item: its own icon (special folders, programs, shortcuts).
    OnDisk(&'a Path),
    /// Only a name and attributes, nothing is read from disk: the icon of
    /// that kind of item.
    Kind(OsString, FILE_FLAGS_AND_ATTRIBUTES),
}

/// The icon Explorer shows for `path`, at `size_px` or the next size the
/// shell has. A path that doesn't exist gets the icon of its file type.
pub fn icon_for_path(path: &Path, size_px: u32) -> Option<IconPixels> {
    let item = if path == Path::new(GENERIC_FOLDER_ICON_PATH) {
        Item::Kind("folder".into(), FILE_ATTRIBUTE_DIRECTORY)
    } else if path == Path::new(GENERIC_DOCUMENT_ICON_PATH) || !path.exists() {
        Item::Kind(path.as_os_str().to_owned(), FILE_ATTRIBUTE_NORMAL)
    } else {
        Item::OnDisk(path)
    };
    let pixels = shell_icon(&item, size_px);
    if pixels.is_none() {
        log::debug!("no shell icon for {}", path.display());
    }
    pixels
}

/// The icon Explorer shows for files with extension `ext` (without the dot),
/// for items that don't exist locally (archive entries).
pub fn icon_for_extension(ext: &str, size_px: u32) -> Option<IconPixels> {
    shell_icon(
        &Item::Kind(format!("file.{ext}").into(), FILE_ATTRIBUTE_NORMAL),
        size_px,
    )
}

fn shell_icon(item: &Item, size_px: u32) -> Option<IconPixels> {
    if size_px == 0 || size_px > 1024 {
        return None;
    }
    let _com = ComApartment::enter();
    // SHGetFileInfoW sometimes finds no icon when threads call it at the
    // same time (about one call in ten with eight threads); one at a time
    // it always does. Each icon is looked up once and then cached.
    let _one_at_a_time = SHELL_LOOKUP.lock().unwrap_or_else(|e| e.into_inner());
    let index = system_icon_index(item)?;
    // SAFETY: COM is initialized on this thread; the list is a shell-owned
    // singleton the returned interface keeps alive.
    let list: IImageList = unsafe { SHGetImageList(image_list_for(size_px)) }.ok()?;
    // SAFETY: `index` came from the system image list.
    let icon = unsafe { list.GetIcon(index, ILD_TRANSPARENT.0) }.ok()?;
    let pixels = icon_pixels(icon);
    // SAFETY: GetIcon hands over a new icon the caller destroys.
    unsafe { DestroyIcon(icon) }.ok();
    pixels
}

/// The smallest system image list whose icons are at least `size_px`.
fn image_list_for(size_px: u32) -> i32 {
    let list = match size_px {
        0..=16 => SHIL_SMALL,
        17..=32 => SHIL_LARGE,
        33..=48 => SHIL_EXTRALARGE,
        _ => SHIL_JUMBO,
    };
    list as i32
}

/// The item's place in the system image list.
fn system_icon_index(item: &Item) -> Option<i32> {
    let (name, attributes, flags) = match item {
        Item::OnDisk(path) => (
            path.as_os_str(),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            SHGFI_SYSICONINDEX,
        ),
        Item::Kind(name, attributes) => (
            name.as_os_str(),
            *attributes,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        ),
    };
    let wide = wide(name);
    let mut info = SHFILEINFOW::default();
    // SAFETY: a NUL-terminated name and a buffer of the size passed.
    let list = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attributes,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    (list != 0).then_some(info.iIcon)
}

pub(crate) fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// The icon's pixels as straight RGBA. Icons without an alpha channel take
/// their transparency from the mask.
fn icon_pixels(icon: HICON) -> Option<IconPixels> {
    let mut info = ICONINFO::default();
    // SAFETY: a valid icon and an ICONINFO to fill.
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let color = bitmap_bgra(info.hbmColor);
    let mask = bitmap_bgra(info.hbmMask);
    // SAFETY: GetIconInfo created both bitmaps for the caller to delete.
    unsafe {
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    let (width, height, mut pixels) = color?;
    if pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
        let (_, _, mask) = mask?;
        apply_mask(&mut pixels, &mask);
    }
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(IconPixels {
        width,
        height,
        rgba: pixels,
    })
}

/// An icon mask is white where the icon is transparent.
fn apply_mask(bgra: &mut [u8], mask_bgra: &[u8]) {
    for (px, mask) in bgra
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(mask_bgra.as_chunks::<4>().0)
    {
        px[3] = if mask[0] == 0 { 255 } else { 0 };
    }
}

/// A bitmap's pixels as 32-bit BGRA, rows top to bottom.
pub(crate) fn bitmap_bgra(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut header = BITMAP::default();
    // SAFETY: a valid bitmap and a BITMAP of the size passed.
    let read = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut header as *mut BITMAP).cast()),
        )
    };
    if read == 0 || header.bmWidth <= 0 || header.bmHeight <= 0 {
        return None;
    }
    let (width, height) = (header.bmWidth, header.bmHeight);
    let mut format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: rows top to bottom.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: the screen DC is released below; the buffer holds `height`
    // rows of `width` 32-bit pixels, as `format` describes.
    let rows = unsafe {
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut format,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        rows
    };
    (rows == height).then_some((width as u32, height as u32, pixels))
}

/// COM for the shell calls, on whichever background thread asks; left again
/// on drop if this call entered it.
pub(crate) struct ComApartment {
    entered: bool,
}

impl ComApartment {
    pub(crate) fn enter() -> Self {
        // SAFETY: no reserved pointer; paired with CoUninitialize on drop.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            entered: result.is_ok(),
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: this thread entered COM in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_visible_pixels(icon: &IconPixels) -> bool {
        icon.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0)
    }

    #[test]
    fn picks_the_smallest_list_that_is_big_enough() {
        assert_eq!(image_list_for(16), SHIL_SMALL as i32);
        assert_eq!(image_list_for(32), SHIL_LARGE as i32);
        assert_eq!(image_list_for(36), SHIL_EXTRALARGE as i32);
        assert_eq!(image_list_for(96), SHIL_JUMBO as i32);
    }

    #[test]
    fn the_mask_makes_white_transparent_and_black_opaque() {
        let mut pixels = vec![9, 9, 9, 0, 9, 9, 9, 0];
        apply_mask(&mut pixels, &[0, 0, 0, 0, 255, 255, 255, 0]);
        assert_eq!(pixels, [9, 9, 9, 255, 9, 9, 9, 0]);
    }

    #[test]
    fn the_generic_folder_and_document_have_icons() {
        for path in [GENERIC_FOLDER_ICON_PATH, GENERIC_DOCUMENT_ICON_PATH] {
            let icon = icon_for_path(Path::new(path), 32).expect(path);
            assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
            assert!(has_visible_pixels(&icon), "{path} is blank");
        }
    }

    #[test]
    fn a_real_folder_and_file_have_icons() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        for path in [dir.path(), file.as_path()] {
            let icon = icon_for_path(path, 32).expect("icon");
            assert!(has_visible_pixels(&icon));
        }
    }

    #[test]
    fn a_file_type_has_an_icon_without_a_file() {
        let icon = icon_for_extension("txt", 32).expect("icon");
        assert!(has_visible_pixels(&icon));
    }

    #[test]
    fn every_thread_gets_its_icon_when_many_ask_at_once() {
        std::thread::scope(|scope| {
            for thread in 0..8 {
                scope.spawn(move || {
                    for call in 0..20 {
                        let icon = match (thread + call) % 2 {
                            0 => icon_for_path(Path::new(GENERIC_FOLDER_ICON_PATH), 32),
                            _ => icon_for_extension("txt", 32),
                        };
                        assert!(icon.is_some(), "thread {thread}, call {call}: no icon");
                    }
                });
            }
        });
    }
}
