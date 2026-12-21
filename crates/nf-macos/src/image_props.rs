//! Image size and colour model from the image header via ImageIO, without
//! decoding the pixels (docs/specs/29-get-info.md "Dimensions", "Color").
//! Blocking but cheap; safe on any thread.

use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFDictionary, CFString, CFURL};
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use objc2_image_io::{
    kCGImagePropertyColorModel, kCGImagePropertyExifDateTimeOriginal,
    kCGImagePropertyExifDictionary, kCGImagePropertyHasAlpha, kCGImagePropertyOrientation,
    kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth, kCGImagePropertyTIFFDateTime,
    kCGImagePropertyTIFFDictionary, CGImageSource,
};

pub use nf_core::desktop::ImageHeader;

fn ns(key: &CFString) -> &NSString {
    // SAFETY: CFString is toll-free bridged with NSString.
    unsafe { &*(key as *const CFString as *const NSString) }
}

/// Read the header of the image at `path`, or `None` if ImageIO can't.
pub fn image_header(path: &Path) -> Option<ImageHeader> {
    autoreleasepool(|_| {
        let url = CFURL::from_file_path(path)?;
        // SAFETY: no options dictionary.
        let source = unsafe { CGImageSource::with_url(&url, None) }?;
        // SAFETY: no options dictionary.
        let props = unsafe { source.properties_at_index(0, None) }?;
        // SAFETY: CFDictionary is toll-free bridged with NSDictionary; the
        // properties dictionary has string keys.
        let dict: &NSDictionary<NSString, AnyObject> = unsafe {
            &*(&*props as *const CFDictionary as *const NSDictionary<NSString, AnyObject>)
        };
        let number = |key: &CFString| -> Option<i64> {
            let value = dict.objectForKey(ns(key))?;
            value.downcast_ref::<NSNumber>().map(|n| n.as_i64())
        };
        // SAFETY: the keys are static CFStrings exported by ImageIO.
        let (width_key, height_key, orientation_key, alpha_key, model_key) = unsafe {
            (
                kCGImagePropertyPixelWidth,
                kCGImagePropertyPixelHeight,
                kCGImagePropertyOrientation,
                kCGImagePropertyHasAlpha,
                kCGImagePropertyColorModel,
            )
        };
        let mut width = u32::try_from(number(width_key)?).ok()?;
        let mut height = u32::try_from(number(height_key)?).ok()?;
        if matches!(number(orientation_key), Some(5..=8)) {
            std::mem::swap(&mut width, &mut height);
        }
        let has_alpha = number(alpha_key).is_some_and(|v| v != 0);
        let color_model = dict
            .objectForKey(ns(model_key))
            .and_then(|v| v.downcast_ref::<NSString>().map(|s| s.to_string()))
            .unwrap_or_default();
        // SAFETY: static CFStrings exported by ImageIO.
        let (exif, exif_date, tiff, tiff_date) = unsafe {
            (
                kCGImagePropertyExifDictionary,
                kCGImagePropertyExifDateTimeOriginal,
                kCGImagePropertyTIFFDictionary,
                kCGImagePropertyTIFFDateTime,
            )
        };
        let text_in = |group: &CFString, key: &CFString| -> Option<String> {
            let group = dict.objectForKey(ns(group))?;
            let group = group.downcast_ref::<NSDictionary>()?;
            // SAFETY: NSString keys, as in the top-level dictionary.
            let group: &NSDictionary<NSString, AnyObject> = unsafe {
                &*(group as *const NSDictionary as *const NSDictionary<NSString, AnyObject>)
            };
            let value = group.objectForKey(ns(key))?;
            value.downcast_ref::<NSString>().map(|s| s.to_string())
        };
        let date_taken = text_in(exif, exif_date).or_else(|| text_in(tiff, tiff_date));
        Some(ImageHeader {
            width,
            height,
            color_model,
            has_alpha,
            date_taken,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_png_header() {
        let path = std::env::temp_dir().join(format!("nf-image-props-{}.png", std::process::id()));
        // A 3 × 2 RGBA PNG produced by the `sips` tool would need a file to
        // convert; write a tiny PNG by hand instead.
        std::fs::write(&path, tiny_png()).unwrap();
        let header = image_header(&path).expect("header");
        assert_eq!((header.width, header.height), (3, 2));
        assert_eq!(header.color_model, "RGB");
        assert!(header.has_alpha);
        assert_eq!(header.date_taken, None);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn not_an_image() {
        assert!(image_header(Path::new("/does/not/exist.png")).is_none());
    }

    /// A valid 3 × 2 RGBA PNG (all pixels transparent black).
    fn tiny_png() -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xedb8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn adler32(data: &[u8]) -> u32 {
            let (mut a, mut b) = (1u32, 0u32);
            for &d in data {
                a = (a + d as u32) % 65521;
                b = (b + a) % 65521;
            }
            (b << 16) | a
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend(data);
            out.extend(&body);
            out.extend(crc32(&body).to_be_bytes());
        }
        let (w, h) = (3u32, 2u32);
        let mut raw = Vec::new();
        for _ in 0..h {
            raw.push(0); // filter: none
            raw.extend(std::iter::repeat_n(0u8, (w * 4) as usize));
        }
        // zlib stream with one stored (uncompressed) block.
        let mut z = vec![0x78, 0x01, 0x01];
        z.extend((raw.len() as u16).to_le_bytes());
        z.extend((!(raw.len() as u16)).to_le_bytes());
        z.extend(&raw);
        z.extend(adler32(&raw).to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend(w.to_be_bytes());
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([8, 6, 0, 0, 0]); // 8-bit RGBA
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &z);
        chunk(&mut png, b"IEND", &[]);
        png
    }
}
