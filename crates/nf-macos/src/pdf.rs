//! PDF pages rendered with the Core Graphics PDF API onto white BGRA
//! bitmaps (docs/specs/32-preview-and-inspector.md §4.2). No AppKit, safe
//! on any thread. Blocking: call from a background thread.

use std::path::Path;

use objc2_core_foundation::{CFRetained, CGAffineTransform, CGRect, CFURL};
use objc2_core_graphics::{CGContext, CGPDFBox, CGPDFDocument, CGPDFPage};

use crate::bitmap::{Bitmap, ImagePixels};

pub use nf_core::desktop::PdfInfo;

fn open(path: &Path) -> Option<CFRetained<CGPDFDocument>> {
    let url = CFURL::from_file_path(path)?;
    let document = CGPDFDocument::with_url(Some(&url))?;
    if CGPDFDocument::is_encrypted(Some(&document)) && !CGPDFDocument::is_unlocked(Some(&document))
    {
        return None;
    }
    Some(document)
}

/// The geometry of a page: its crop box and rotation (0, 90, 180, 270).
fn geometry(page: &CGPDFPage) -> (CGRect, i32) {
    let crop = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox);
    let rotation = CGPDFPage::rotation_angle(Some(page)).rem_euclid(360);
    (crop, rotation)
}

/// Displayed size of a page with `crop` rotated by `rotation` degrees.
pub fn rotated_size(width: f64, height: f64, rotation: i32) -> (f64, f64) {
    if rotation.rem_euclid(180) == 90 {
        (height, width)
    } else {
        (width, height)
    }
}

/// The page-to-display transform (before scaling) that puts a page with
/// crop box `(x, y, w, h)` rotated clockwise by `rotation` upright at the
/// origin.
pub fn upright_transform(x: f64, y: f64, w: f64, h: f64, rotation: i32) -> CGAffineTransform {
    let t = |a, b, c, d, tx, ty| CGAffineTransform { a, b, c, d, tx, ty };
    match rotation.rem_euclid(360) {
        90 => t(0.0, -1.0, 1.0, 0.0, -y, x + w),
        180 => t(-1.0, 0.0, 0.0, -1.0, x + w, y + h),
        270 => t(0.0, 1.0, -1.0, 0.0, y + h, -x),
        _ => t(1.0, 0.0, 0.0, 1.0, -x, -y),
    }
}

/// Page count and first-page size, or `None` if the file isn't a readable
/// PDF (or is locked).
pub fn pdf_info(path: &Path) -> Option<PdfInfo> {
    let document = open(path)?;
    let page_count = CGPDFDocument::number_of_pages(Some(&document));
    let first = CGPDFDocument::page(Some(&document), 1)?;
    let (crop, rotation) = geometry(&first);
    let (width, height) = rotated_size(crop.size.width, crop.size.height, rotation);
    (page_count > 0 && width > 0.0 && height > 0.0).then_some(PdfInfo {
        page_count,
        width,
        height,
    })
}

/// Render page `number` (1-based) `width_px` pixels wide on white. The
/// height follows the page's aspect ratio and is capped at `max_height_px`
/// (the width shrinks to keep the ratio). Out-of-range pages give `None`.
pub fn render_page(
    path: &Path,
    number: usize,
    width_px: u32,
    max_height_px: u32,
) -> Option<ImagePixels> {
    if number == 0 || width_px == 0 {
        return None;
    }
    let document = open(path)?;
    if number > CGPDFDocument::number_of_pages(Some(&document)) {
        return None;
    }
    let page = CGPDFDocument::page(Some(&document), number)?;
    let (crop, rotation) = geometry(&page);
    let (w, h) = rotated_size(crop.size.width, crop.size.height, rotation);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (mut px_w, mut px_h) = (width_px as f64, (width_px as f64 * h / w).round());
    if px_h > max_height_px as f64 {
        px_h = max_height_px as f64;
        px_w = (px_h * w / h).round().max(1.0);
    }
    let bitmap = Bitmap::new(px_w as u32, px_h.max(1.0) as u32, true)?;
    bitmap.fill_white();
    let context = Some(&*bitmap.context);
    let scale = px_w / w;
    CGContext::scale_ctm(context, scale, scale);
    CGContext::concat_ctm(
        context,
        upright_transform(
            crop.origin.x,
            crop.origin.y,
            crop.size.width,
            crop.size.height,
            rotation,
        ),
    );
    CGContext::clip_to_rect(context, crop);
    CGContext::draw_pdf_page(context, Some(&page));
    Some(bitmap.into_pixels(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(t: CGAffineTransform, x: f64, y: f64) -> (f64, f64) {
        (t.a * x + t.c * y + t.tx, t.b * x + t.d * y + t.ty)
    }

    #[test]
    fn rotations_keep_the_page_in_view() {
        // A 100 × 200 crop box at (10, 20).
        let (x, y, w, h) = (10.0, 20.0, 100.0, 200.0);
        for rotation in [0, 90, 180, 270] {
            let t = upright_transform(x, y, w, h, rotation);
            let (dw, dh) = rotated_size(w, h, rotation);
            for (px, py) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                let (dx, dy) = apply(t, px, py);
                assert!(
                    (-1e-9..=dw + 1e-9).contains(&dx) && (-1e-9..=dh + 1e-9).contains(&dy),
                    "rotation {rotation}: ({px}, {py}) → ({dx}, {dy})"
                );
            }
        }
        // 90° clockwise: the page's top-left corner ends up top-right.
        let t = upright_transform(x, y, w, h, 90);
        assert_eq!(apply(t, x, y + h), (200.0, 100.0));
    }

    #[test]
    fn rotated_sizes() {
        assert_eq!(rotated_size(100.0, 200.0, 0), (100.0, 200.0));
        assert_eq!(rotated_size(100.0, 200.0, 90), (200.0, 100.0));
        assert_eq!(rotated_size(100.0, 200.0, 270), (200.0, 100.0));
    }

    #[test]
    fn not_a_pdf() {
        assert!(pdf_info(Path::new("/does/not/exist.pdf")).is_none());
        assert!(render_page(Path::new("/does/not/exist.pdf"), 1, 100, 1000).is_none());
    }

    #[test]
    fn renders_a_system_pdf() {
        let path = Path::new("/System/Library/ProductDocuments/ProductGuides/ENERGY STAR.pdf");
        if !path.exists() {
            return;
        }
        let info = pdf_info(path).expect("info");
        assert!(info.page_count >= 1);
        let page = render_page(path, 1, 700, 12_000).expect("page");
        assert_eq!(page.width, 700);
        let expected = (700.0 * info.height / info.width).round() as u32;
        assert!(page.height.abs_diff(expected) <= 1);
        let inked = page
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] < 200)
            .count();
        assert!(inked > 100, "page is blank");
        assert!(render_page(path, info.page_count + 1, 700, 12_000).is_none());
    }
}
