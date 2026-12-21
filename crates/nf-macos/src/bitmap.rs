//! Pixel buffers drawn with Core Graphics, in the layout GPUI's
//! `RenderImage` expects: BGRA, straight (not premultiplied) alpha, rows top
//! to bottom. Safe to use from any thread.

use std::ffi::c_void;

use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGInterpolationQuality,
};

/// Largest side accepted for any bitmap (spec 32 §4.1).
pub const MAX_SIDE: u32 = 8192;

/// `kCGBitmapByteOrder32Little`: with alpha "first" this stores B, G, R, A.
const BYTE_ORDER_32_LITTLE: u32 = 2 << 12;

pub use nf_core::desktop::ImagePixels;

/// A BGRA bitmap context we own the memory of.
pub(crate) struct Bitmap {
    pub context: CFRetained<CGContext>,
    data: Vec<u8>,
    width: usize,
    height: usize,
}

impl Bitmap {
    /// A `width` × `height` context. `opaque` skips the alpha channel (the
    /// caller fills a background first).
    pub fn new(width: u32, height: u32, opaque: bool) -> Option<Bitmap> {
        if width == 0 || height == 0 || width > MAX_SIDE * 2 || height > MAX_SIDE * 2 {
            return None;
        }
        let (w, h) = (width as usize, height as usize);
        let mut data = vec![0u8; w * h * 4];
        let space = CGColorSpace::new_device_rgb()?;
        let alpha = if opaque {
            CGImageAlphaInfo::NoneSkipFirst
        } else {
            CGImageAlphaInfo::PremultipliedFirst
        };
        // SAFETY: `data` holds `w * 4 * h` bytes and outlives the context
        // (both live in the returned struct; the context is dropped first).
        let context = unsafe {
            CGBitmapContextCreate(
                data.as_mut_ptr().cast::<c_void>(),
                w,
                h,
                8,
                w * 4,
                Some(&space),
                alpha.0 | BYTE_ORDER_32_LITTLE,
            )
        }?;
        CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
        Some(Bitmap {
            context,
            data,
            width: w,
            height: h,
        })
    }

    pub fn rect(&self) -> CGRect {
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(self.width as f64, self.height as f64),
        )
    }

    /// Fill everything with opaque white.
    pub fn fill_white(&self) {
        CGContext::set_rgb_fill_color(Some(&self.context), 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(Some(&self.context), self.rect());
    }

    /// The finished pixels. Opaque bitmaps get alpha 255; others are
    /// converted to straight alpha.
    pub fn into_pixels(self, opaque: bool) -> ImagePixels {
        let Bitmap {
            context,
            mut data,
            width,
            height,
        } = self;
        drop(context);
        if opaque {
            for px in data.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        } else {
            unpremultiply_bgra(&mut data);
        }
        ImagePixels {
            width: width as u32,
            height: height as u32,
            bgra: data,
        }
    }
}

/// Draw `image` into a new bitmap of its own size (rejecting images larger
/// than [`MAX_SIDE`]). With `on_white`, transparent areas become white.
pub(crate) fn rasterize(image: &CGImage, on_white: bool) -> Option<ImagePixels> {
    let width = CGImage::width(Some(image)) as u32;
    let height = CGImage::height(Some(image)) as u32;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let bitmap = Bitmap::new(width, height, on_white)?;
    if on_white {
        bitmap.fill_white();
    }
    CGContext::draw_image(Some(&bitmap.context), bitmap.rect(), Some(image));
    Some(bitmap.into_pixels(on_white))
}

/// Premultiplied BGRA to straight alpha, in place.
pub fn unpremultiply_bgra(bgra: &mut [u8]) {
    for px in bgra.as_chunks_mut::<4>().0 {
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
    fn unpremultiplies() {
        let mut px = [32, 0, 64, 128];
        unpremultiply_bgra(&mut px);
        assert_eq!(px, [64, 0, 128, 128]);
    }

    #[test]
    fn white_bitmap_is_opaque_white() {
        let bitmap = Bitmap::new(4, 3, true).unwrap();
        bitmap.fill_white();
        let pixels = bitmap.into_pixels(true);
        assert_eq!((pixels.width, pixels.height), (4, 3));
        assert!(pixels.bgra.iter().all(|&b| b == 255));
    }

    #[test]
    fn rejects_empty_bitmaps() {
        assert!(Bitmap::new(0, 10, false).is_none());
    }
}
