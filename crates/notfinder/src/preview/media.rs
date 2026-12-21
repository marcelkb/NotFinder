//! Audio and video previews (spec 32 §4.8): a poster or artwork, the
//! native AVKit player placed over the preview's media slot, and details
//! from Spotlight.
//!
//! The player is a native view, which always draws above GPUI content, so
//! [`PlayerSlot`] hides it whenever the slot isn't painted or anything
//! (an overlay) may cover it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crate::platform::media::NativePlayer;
use gpui::{
    canvas, div, img, prelude::*, px, AnyElement, Bounds, ObjectFit, Pixels, RenderImage,
    SharedString, StyledImage, Window,
};
use nf_core::info::media::{MediaDetails, ATTRIBUTES};

use super::image::Picture;
use crate::theme::Colors;

const AUDIO_BAR_HEIGHT: f32 = 46.0;
const MIN_VIDEO_HEIGHT: f32 = 120.0;
const ARTWORK_MAX: f32 = 320.0;

#[derive(Debug)]
pub struct MediaPreview {
    pub path: PathBuf,
    pub is_video: bool,
    pub playable: bool,
    pub poster: Option<Picture>,
    pub details: Vec<(&'static str, String)>,
}

impl MediaPreview {
    pub fn byte_size(&self) -> usize {
        self.poster.as_ref().map_or(0, |p| p.byte_size()) + 1024
    }
}

/// Poster frame / artwork and Spotlight details. Blocking.
pub fn build(path: &Path, name: &str, video: bool, playable: bool) -> MediaPreview {
    let max_px = if video {
        super::content::THUMBNAIL_PX
    } else {
        (ARTWORK_MAX * 2.0) as u32
    };
    let poster = super::content::thumbnail(path, name, max_px);
    let size = std::fs::metadata(path).ok().map(|m| m.len());
    let details = MediaDetails::parse(
        &crate::platform::tools::media_metadata(path, ATTRIBUTES),
        size,
    );
    MediaPreview {
        path: path.to_path_buf(),
        is_video: video,
        playable,
        poster,
        details: details.rows(),
    }
}

/// The native player of one window, shared with the paint callback.
#[derive(Clone, Default)]
pub struct PlayerSlot {
    player: Rc<RefCell<Option<NativePlayer>>>,
}

impl PlayerSlot {
    /// Pause and hide the player (the slot isn't shown).
    pub fn hide(&self) {
        if let Some(player) = self.player.borrow_mut().as_mut() {
            player.set_visible(false);
        }
    }

    /// Stop playback and forget the file (another item is shown).
    pub fn unload(&self) {
        if let Some(player) = self.player.borrow_mut().as_mut() {
            player.unload();
        }
    }

    /// An element that keeps the native player over its own bounds while
    /// it is painted. `show` false hides the player (overlays are open).
    fn element(&self, path: PathBuf, video: bool, show: bool) -> impl IntoElement {
        let slot = self.player.clone();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, (), window: &mut Window, _cx| {
                let mut player = slot.borrow_mut();
                if !show {
                    if let Some(player) = player.as_mut() {
                        player.set_visible(false);
                    }
                    return;
                }
                if player.is_none() {
                    *player = create_player(window);
                }
                let Some(player) = player.as_mut() else {
                    return;
                };
                player.load(&path, video);
                let origin = bounds.origin;
                player.set_frame(
                    f32::from(origin.x) as f64,
                    f32::from(origin.y) as f64,
                    f32::from(bounds.size.width) as f64,
                    f32::from(bounds.size.height) as f64,
                );
                player.set_visible(true);
            },
        )
        .size_full()
    }
}

fn create_player(window: &Window) -> Option<NativePlayer> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI's window handle points at the live content NSView, and
    // painting happens on the main thread.
    unsafe { NativePlayer::new(appkit.ns_view.as_ptr()) }
}

fn details(rows: &[(&'static str, String)], theme: &Colors) -> AnyElement {
    div()
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(3.))
        .text_size(px(12.))
        .children(rows.iter().map(|(label, value)| {
            div()
                .flex()
                .flex_row()
                .child(
                    div()
                        .flex_none()
                        .w(px(84.))
                        .text_color(theme.text_dim)
                        .child(*label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text)
                        .child(SharedString::from(value.clone())),
                )
        }))
        .into_any_element()
}

/// The media preview. `native` says whether the native player may be shown
/// (local item, no overlay open, preview visible); `icon` is the 128 px
/// file icon for audio without artwork.
pub fn render(
    media: &MediaPreview,
    slot: &PlayerSlot,
    native: bool,
    icon: Option<Arc<RenderImage>>,
    theme: &Colors,
) -> AnyElement {
    let play_here = media.playable && native;
    if !play_here {
        slot.hide();
    }
    let poster = media.poster.as_ref().map(|p| p.image.clone());
    let body = if media.is_video {
        let mut frame = div()
            .relative()
            .flex_1()
            .min_h(px(MIN_VIDEO_HEIGHT))
            .w_full()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(gpui::black())
            .children(poster.map(|p| {
                div()
                    .absolute()
                    .inset_0()
                    .child(img(p).object_fit(ObjectFit::Contain).size_full())
            }));
        if play_here {
            frame = frame.child(div().absolute().inset_0().child(slot.element(
                media.path.clone(),
                true,
                true,
            )));
        }
        frame.into_any_element()
    } else {
        let artwork = match (poster, icon) {
            (Some(p), _) => img(p)
                .object_fit(ObjectFit::Contain)
                .max_w(px(ARTWORK_MAX))
                .max_h(px(ARTWORK_MAX))
                .w_full()
                .h(px(ARTWORK_MAX))
                .into_any_element(),
            (None, Some(icon)) => img(icon).size(px(128.)).into_any_element(),
            (None, None) => div().size(px(128.)).into_any_element(),
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(artwork)
            .when(play_here, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w_full()
                        .h(px(AUDIO_BAR_HEIGHT))
                        .child(slot.element(media.path.clone(), false, true)),
                )
            })
            .into_any_element()
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(body)
        .when(!media.playable, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(theme.text_dim)
                    .child("This format can't play here — open it in its app"),
            )
        })
        .when(!media.details.is_empty(), |d| {
            d.child(details(&media.details, theme))
        })
        .into_any_element()
}
