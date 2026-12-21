//! Thumbnails from the Windows shell: the picture Explorer shows in its
//! large icon views, made by the thumbnail handler registered for the file
//! type (images, and PDF, video or Office files where a handler is
//! installed). The counterpart of Quick Look thumbnails on macOS.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

pub use nf_core::desktop::ImagePixels;
use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};

use crate::icons::{bitmap_bgra, wide, ComApartment};

/// How long to wait for a thumbnail before giving up (spec 32 §2).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(8);

/// A thumbnail of `path` whose longest side is at most `max_side_px`
/// pixels. With `on_white`, transparent areas are drawn on white (document
/// pages stay readable on dark themes). `None` when the file type has no
/// thumbnail handler (its icon is not used instead) or the handler takes
/// longer than `timeout`.
pub fn thumbnail(
    path: &Path,
    max_side_px: u32,
    on_white: bool,
    timeout: Duration,
) -> Option<ImagePixels> {
    if max_side_px == 0 {
        return None;
    }
    let path: PathBuf = path.to_owned();
    let (tx, rx) = mpsc::channel();
    // A handler that hangs keeps only this thread, not the caller.
    std::thread::spawn(move || {
        let _ = tx.send(shell_thumbnail(&path, max_side_px, on_white));
    });
    rx.recv_timeout(timeout).ok().flatten()
}

fn shell_thumbnail(path: &Path, max_side_px: u32, on_white: bool) -> Option<ImagePixels> {
    let _com = ComApartment::enter();
    // A parsing name only knows backslashes: `C:/x/y.png` fails to resolve.
    let name: Vec<u16> = wide(path.as_os_str())
        .into_iter()
        .map(|unit| {
            if unit == u16::from(b'/') {
                u16::from(b'\\')
            } else {
                unit
            }
        })
        .collect();
    // SAFETY: COM is initialized on this thread; a NUL-terminated path.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }.ok()?;
    let side = max_side_px.min(i32::MAX as u32) as i32;
    let size = SIZE { cx: side, cy: side };
    // SAFETY: a valid factory; the bitmap it returns is ours to delete.
    let bitmap =
        unsafe { factory.GetImage(size, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY) }.ok()?;
    let pixels = bitmap_bgra(bitmap);
    // SAFETY: GetImage created the bitmap for the caller.
    unsafe {
        let _ = DeleteObject(bitmap.into());
    }
    let (width, height, mut bgra) = pixels?;
    to_straight_alpha(&mut bgra, on_white);
    Some(ImagePixels {
        width,
        height,
        bgra,
    })
}

/// The shell's premultiplied BGRA to straight alpha, in place. A bitmap
/// whose alpha is 0 everywhere has none (opaque images): it becomes opaque.
/// With `on_white`, every pixel is put on white and becomes opaque. Pure.
fn to_straight_alpha(bgra: &mut [u8], on_white: bool) {
    let pixels = bgra.as_chunks_mut::<4>().0;
    let has_alpha = pixels.iter().any(|px| px[3] != 0);
    for px in pixels {
        if !has_alpha {
            px[3] = 255;
            continue;
        }
        let alpha = px[3];
        if on_white {
            for channel in &mut px[..3] {
                *channel = channel.saturating_add(255 - alpha);
            }
            px[3] = 255;
        } else if alpha > 0 && alpha < 255 {
            for channel in &mut px[..3] {
                *channel =
                    ((*channel as u32 * 255 + alpha as u32 / 2) / alpha as u32).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG_ENOUGH: Duration = Duration::from_secs(20);

    fn png(path: &Path, width: u32, height: u32, rgba: [u8; 4]) {
        image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
            .save(path)
            .unwrap();
    }

    // ===== Core behavior =====

    #[test]
    fn an_image_gets_a_thumbnail_that_fits_and_keeps_its_colour() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        png(&path, 400, 200, [200, 30, 10, 255]);
        let pixels = thumbnail(&path, 100, false, LONG_ENOUGH).expect("a thumbnail");
        assert!(pixels.width <= 100 && pixels.height <= 100, "{pixels:?}");
        assert!(pixels.width > pixels.height, "keeps the aspect: {pixels:?}");
        let middle = ((pixels.height / 2 * pixels.width + pixels.width / 2) * 4) as usize;
        let bgra = &pixels.bgra[middle..middle + 4];
        assert!(
            bgra[2] > 150 && bgra[1] < 80 && bgra[0] < 80,
            "red: {bgra:?}"
        );
        assert_eq!(bgra[3], 255);
    }

    #[test]
    fn a_path_with_forward_slashes_gets_a_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slashes.png");
        png(&path, 40, 40, [10, 200, 10, 255]);
        let forward = PathBuf::from(path.to_string_lossy().replace('\\', "/"));
        assert!(thumbnail(&forward, 32, false, LONG_ENOUGH).is_some());
    }

    #[test]
    fn premultiplied_pixels_become_straight() {
        // Half-transparent red, premultiplied: 100 of 200.
        let mut bgra = vec![0, 0, 100, 128, 0, 0, 0, 0];
        to_straight_alpha(&mut bgra, false);
        assert_eq!(bgra, vec![0, 0, 199, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn on_white_fills_transparent_areas_with_white() {
        let mut bgra = vec![0, 0, 100, 128, 0, 0, 0, 0];
        to_straight_alpha(&mut bgra, true);
        assert_eq!(bgra, vec![127, 127, 227, 255, 255, 255, 255, 255]);
    }

    // ===== Coverage and null checks =====

    #[test]
    fn a_bitmap_without_alpha_is_opaque() {
        let mut bgra = vec![10, 20, 30, 0, 40, 50, 60, 0];
        to_straight_alpha(&mut bgra, false);
        assert_eq!(bgra, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn plain_text_and_missing_files_have_no_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "hello").unwrap();
        assert!(thumbnail(&text, 100, false, LONG_ENOUGH).is_none());
        assert!(thumbnail(&dir.path().join("missing.png"), 100, false, LONG_ENOUGH).is_none());
        assert!(thumbnail(&text, 0, false, LONG_ENOUGH).is_none());
    }
}
