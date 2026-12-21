//! Image previews and the "No preview" placeholder (spec 32 §4.1, §4.9),
//! plus the conversion of platform pixels into GPUI images.

use std::sync::Arc;

use crate::platform::ImagePixels;
use gpui::{div, img, prelude::*, px, AnyElement, App, ObjectFit, RenderImage, StyledImage};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

use crate::theme::Colors;

/// A decoded image ready for GPUI, with its pixel size.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}×{})", self.width, self.height)
    }
}

impl Picture {
    /// Wrap BGRA pixels (straight alpha) as a GPUI image.
    pub fn from_pixels(pixels: ImagePixels) -> Option<Picture> {
        let (width, height) = (pixels.width, pixels.height);
        let buffer = RgbaImage::from_raw(width, height, pixels.bgra)?;
        let image = RenderImage::new(SmallVec::from_elem(Frame::new(buffer), 1));
        Some(Picture {
            image: Arc::new(image),
            width,
            height,
        })
    }

    /// Estimated memory: width × height × 4.
    pub fn byte_size(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Size in points for a Retina (×2) image.
    pub fn points(&self) -> (f32, f32) {
        (self.width as f32 / 2.0, self.height as f32 / 2.0)
    }
}

/// Free the GPU copy of an image that is no longer cached.
pub fn release(image: Arc<RenderImage>, cx: &mut App) {
    cx.drop_image(image, None);
}

/// The image centred, scaled down to fit (never up beyond its own size),
/// with rounded corners and 8 px padding.
pub fn render(picture: &Picture) -> AnyElement {
    let (w, h) = picture.points();
    div()
        .size_full()
        .p(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            img(picture.image.clone())
                .object_fit(ObjectFit::Contain)
                .w_full()
                .h_full()
                .max_w(px(w))
                .max_h(px(h))
                .rounded(px(6.)),
        )
        .into_any_element()
}

/// The item's 96 px icon with a dim "No preview" note.
pub fn no_preview(icon: Option<Arc<RenderImage>>, theme: &Colors) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .children(icon.map(|icon| img(icon).size(px(96.))))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_dim)
                .child("No preview"),
        )
        .into_any_element()
}
