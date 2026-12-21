//! File icons from NSWorkspace as plain RGBA pixels.
//!
//! The app decides what to cache (see `nf_core::icon_key`); this module only
//! renders. Safe to call from background threads: each call draws into its
//! own bitmap context inside its own autorelease pool.

use std::path::Path;
use std::ptr;

use objc2::rc::autoreleasepool;
use objc2::AllocAnyThread;
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace,
    NSGraphicsContext, NSImage, NSImageInterpolation, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

pub use nf_core::desktop::IconPixels;

/// The Finder icon of `path` rendered at `size_px` × `size_px` pixels.
pub fn icon_for_path(path: &Path, size_px: u32) -> Option<IconPixels> {
    autoreleasepool(|_| {
        let image = NSWorkspace::sharedWorkspace()
            .iconForFile(&NSString::from_str(&path.to_string_lossy()));
        let pixels = render(&image, size_px);
        if pixels.is_none() {
            log::debug!("could not render the icon of {}", path.display());
        }
        pixels
    })
}

/// The icon macOS shows for files with extension `ext` (without the dot),
/// for items that don't exist locally (archive entries).
pub fn icon_for_extension(ext: &str, size_px: u32) -> Option<IconPixels> {
    autoreleasepool(|_| {
        #[allow(deprecated)] // iconForContentType needs a UTType; this is equivalent
        let image = NSWorkspace::sharedWorkspace().iconForFileType(&NSString::from_str(ext));
        render(&image, size_px)
    })
}

fn render(image: &NSImage, size: u32) -> Option<IconPixels> {
    if size == 0 || size > 1024 {
        return None;
    }
    let side = size as isize;
    // SAFETY: a null plane pointer asks AppKit to allocate the buffer; the
    // other arguments describe a valid 8-bit RGBA meshed layout.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            ptr::null_mut(),
            side,
            side,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat::empty(),
            0,
            32,
        )
    }?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    ctx.setImageInterpolation(NSImageInterpolation::High);
    let rect = NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(size as f64, size as f64),
    );
    image.drawInRect_fromRect_operation_fraction(
        rect,
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
        NSCompositingOperation::Copy,
        1.0,
    );
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();

    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    let bytes_per_row = rep.bytesPerRow() as usize;
    let row_len = size as usize * 4;
    let mut rgba = Vec::with_capacity(row_len * size as usize);
    for row in 0..size as usize {
        // SAFETY: the rep owns `bytes_per_row * size` bytes and is alive.
        let src = unsafe { std::slice::from_raw_parts(data.add(row * bytes_per_row), row_len) };
        rgba.extend_from_slice(src);
    }
    unpremultiply(&mut rgba);
    Some(IconPixels {
        width: size,
        height: size,
        rgba,
    })
}

/// Convert premultiplied RGBA to straight alpha in place.
pub fn unpremultiply(rgba: &mut [u8]) {
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for px in pixels {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiply_restores_color() {
        let mut px = [64, 0, 32, 128];
        unpremultiply(&mut px);
        assert_eq!(px, [128, 0, 64, 128]);
        let mut clear = [0, 0, 0, 0];
        unpremultiply(&mut clear);
        assert_eq!(clear, [0, 0, 0, 0]);
    }

    #[test]
    fn renders_a_folder_icon() {
        let icon = icon_for_path(Path::new("/Applications"), 32).expect("icon");
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert!(
            icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0),
            "icon is fully transparent"
        );
    }

    #[test]
    fn renders_on_a_background_thread() {
        let handle = std::thread::spawn(|| icon_for_path(Path::new("/"), 16));
        let icon = handle.join().unwrap().expect("icon");
        assert_eq!(icon.width, 16);
    }
}
