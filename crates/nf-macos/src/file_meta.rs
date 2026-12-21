//! The values of the metadata columns (docs/specs/40-extended-features.md
//! F30) for one file: Spotlight's index first (one in-process lookup, no
//! file access), then the file itself where Spotlight knows nothing (images
//! through ImageIO, PDFs through Core Graphics). Blocking; safe on any
//! thread.

use std::path::Path;
use std::time::{Duration, SystemTime};

use objc2::rc::autoreleasepool;
use objc2::{msg_send, AllocAnyThread};
use objc2_av_foundation::AVURLAsset;
use objc2_foundation::{
    NSDate, NSMetadataItem, NSMetadataItemContentCreationDateKey, NSMetadataItemDurationSecondsKey,
    NSMetadataItemNumberOfPagesKey, NSMetadataItemPixelHeightKey, NSMetadataItemPixelWidthKey,
    NSNumber, NSString, NSURL,
};

pub use nf_core::desktop::SpotlightMeta;

/// Spotlight's values for `path`; all `None` for files it hasn't indexed
/// (a volume with indexing off, an excluded folder, a file just created).
pub fn spotlight_meta(path: &Path) -> SpotlightMeta {
    autoreleasepool(|_| {
        let Some(url) = NSURL::from_file_path(path) else {
            return SpotlightMeta::default();
        };
        let Some(item) = NSMetadataItem::initWithURL(NSMetadataItem::alloc(), &url) else {
            return SpotlightMeta::default();
        };
        let number = |key: &NSString| -> Option<f64> {
            let value = item.valueForAttribute(key)?;
            value
                .downcast_ref::<NSNumber>()
                .map(|n| n.as_f64())
                .filter(|v| v.is_finite())
        };
        let count = |key: &NSString| -> Option<u32> {
            number(key)
                .filter(|v| *v >= 0.0 && *v <= u32::MAX as f64)
                .map(|v| v as u32)
        };
        // SAFETY: static NSStrings exported by Foundation.
        let (created, width, height, duration, pages) = unsafe {
            (
                NSMetadataItemContentCreationDateKey,
                NSMetadataItemPixelWidthKey,
                NSMetadataItemPixelHeightKey,
                NSMetadataItemDurationSecondsKey,
                NSMetadataItemNumberOfPagesKey,
            )
        };
        let content_created = item.valueForAttribute(created).and_then(|value| {
            let date = value.downcast_ref::<NSDate>()?;
            let secs = date.timeIntervalSince1970();
            (secs.is_finite() && secs > 0.0)
                .then(|| SystemTime::UNIX_EPOCH + Duration::from_secs_f64(secs))
        });
        SpotlightMeta {
            content_created,
            width: count(width),
            height: count(height),
            duration_secs: number(duration),
            pages: count(pages),
        }
    })
}

/// `CMTime` (Core Media), declared here so the `duration` of an AVAsset
/// can be read without the Core Media bindings.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: matches Core Media's `CMTime` layout (`{?=qiIq}`).
unsafe impl objc2::Encode for CMTime {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

/// The length of an audio or video file read from the file through
/// AVFoundation (for files Spotlight hasn't indexed).
pub fn av_duration(path: &Path) -> Option<f64> {
    /// `kCMTimeFlags_Valid`.
    const VALID: u32 = 1;
    autoreleasepool(|_| {
        let url = NSURL::from_file_path(path)?;
        // SAFETY: no options dictionary.
        let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) };
        // SAFETY: `duration` returns a CMTime by value (loads synchronously).
        let time: CMTime = unsafe { msg_send![&*asset, duration] };
        if time.flags & VALID == 0 || time.timescale <= 0 {
            return None;
        }
        let secs = time.value as f64 / f64::from(time.timescale);
        (secs.is_finite() && secs > 0.0).then_some(secs)
    })
}

/// A PDF's page count read from the file.
pub fn pdf_pages(path: &Path) -> Option<u32> {
    crate::pdf::pdf_info(path).and_then(|info| u32::try_from(info.page_count).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_files_have_no_values() {
        let meta = spotlight_meta(Path::new("/does/not/exist/nf-meta.jpg"));
        assert_eq!(meta, SpotlightMeta::default());
        assert_eq!(pdf_pages(Path::new("/does/not/exist/nf-meta.pdf")), None);
        assert_eq!(av_duration(Path::new("/does/not/exist/nf-meta.m4a")), None);
    }

    #[test]
    fn system_sounds_have_a_length() {
        let secs = av_duration(Path::new("/System/Library/Sounds/Glass.aiff"))
            .expect("Glass.aiff has a duration");
        assert!(secs > 0.5 && secs < 5.0, "{secs}");
    }
}
