//! The continuous PDF view (spec 32 §4.2): every page in one vertical
//! scroll, rendered lazily with Core Graphics on worker threads at bucketed
//! widths, zoomable, with a floating page / zoom pill.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use gpui::{
    div, img, prelude::*, px, uniform_list, App, Context, Global, IntoElement,
    ListHorizontalSizingBehavior, ObjectFit, Render, SharedString, StyledImage,
    UniformListScrollHandle, Window,
};

use super::cache::Lru;
use super::content::PdfDoc;
use super::image::Picture;
use crate::theme::ActiveTheme;

/// Zoom levels; index 2 (100 %) is "Fit" (the page as wide as the view).
pub const ZOOMS: [f32; 9] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0];
const FIT: usize = 2;
/// Rendered widths in pixels.
const BUCKETS: [u32; 5] = [700, 1000, 1400, 2000, 2800];
const MAX_HEIGHT_PX: u32 = 12_000;
const PAGE_GAP: f32 = 10.0;
/// The view is this much wider than a page at 100 %.
const MARGIN: f32 = 20.0;
const CACHE_BYTES: usize = 220 * 1000 * 1000;

/// The smallest bucket at least twice the displayed width (Retina), else
/// the largest.
pub fn bucket_for(displayed_width: f32) -> u32 {
    let wanted = (displayed_width * 2.0).ceil() as u32;
    BUCKETS
        .iter()
        .copied()
        .find(|&b| b >= wanted)
        .unwrap_or(BUCKETS[BUCKETS.len() - 1])
}

/// The 1-based page whose slot contains the point 0.4 slot heights below
/// the top of the visible area.
pub fn current_page(scroll_top: f32, slot_height: f32, page_count: usize) -> usize {
    if slot_height <= 0.0 || page_count == 0 {
        return 1;
    }
    let point = scroll_top.max(0.0) + 0.4 * slot_height;
    ((point / slot_height).floor() as usize + 1).clamp(1, page_count)
}

/// A rendered page of one version of a file at one width.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PageKey {
    path: PathBuf,
    modified: Option<SystemTime>,
    page: usize,
    width: u32,
}

/// Rendered pages of every PDF, most recently used first, ≤ ~220 MB.
struct PageCache(Lru<PageKey, Picture>);

impl Global for PageCache {}

fn cache(cx: &mut App) -> &mut Lru<PageKey, Picture> {
    if !cx.has_global::<PageCache>() {
        cx.set_global(PageCache(Lru::new(10_000, CACHE_BYTES)));
    }
    &mut cx.global_mut::<PageCache>().0
}

pub struct PdfView {
    doc: PdfDoc,
    modified: Option<SystemTime>,
    zoom: usize,
    scroll: UniformListScrollHandle,
    /// Width available to the view (set by the inspector).
    width: f32,
    inflight: HashSet<(usize, u32)>,
}

impl PdfView {
    pub fn new(doc: PdfDoc, width: f32) -> Self {
        let modified = std::fs::metadata(&doc.path).and_then(|m| m.modified()).ok();
        PdfView {
            doc,
            modified,
            zoom: FIT,
            scroll: UniformListScrollHandle::new(),
            width,
            inflight: HashSet::new(),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.doc.path
    }

    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if (self.width - width).abs() > 0.5 {
            self.width = width;
            cx.notify();
        }
    }

    /// Page size in points at the current zoom.
    fn page_size(&self) -> (f32, f32) {
        let fit = (self.width - MARGIN).max(40.0);
        let w = fit * ZOOMS[self.zoom];
        let aspect = (self.doc.info.height / self.doc.info.width) as f32;
        (w, w * aspect)
    }

    fn slot_height(&self) -> f32 {
        self.page_size().1 + PAGE_GAP
    }

    fn scroll_top(&self) -> f32 {
        -f32::from(self.scroll.0.borrow().base_handle.offset().y)
    }

    fn current_page(&self) -> usize {
        current_page(
            self.scroll_top(),
            self.slot_height(),
            self.doc.info.page_count,
        )
    }

    /// ⌥↑ / ⌥↓: scroll by `delta` points.
    pub fn scroll_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let max = f32::from(handle.max_offset().height);
        let mut offset = handle.offset();
        offset.y = px((f32::from(offset.y) - delta).clamp(-max, 0.0));
        handle.set_offset(offset);
        cx.notify();
    }

    /// Change the zoom by `steps` levels (0 = back to Fit), keeping the
    /// current page in view.
    pub fn zoom(&mut self, steps: isize, cx: &mut Context<Self>) {
        let page = self.current_page();
        let new = if steps == 0 {
            FIT
        } else {
            (self.zoom as isize + steps).clamp(0, ZOOMS.len() as isize - 1) as usize
        };
        if new == self.zoom {
            return;
        }
        self.zoom = new;
        let top = (page - 1) as f32 * self.slot_height();
        let handle = self.scroll.0.borrow().base_handle.clone();
        handle.set_offset(gpui::point(px(0.), px(-top)));
        cx.notify();
    }

    fn key(&self, page: usize, width: u32) -> PageKey {
        PageKey {
            path: self.doc.path.clone(),
            modified: self.modified,
            page,
            width,
        }
    }

    /// The best image of `page` for `bucket`: the exact one, else the
    /// closest width already rendered (zooming never flashes blank).
    fn page_image(&mut self, page: usize, bucket: u32, cx: &mut Context<Self>) -> Option<Picture> {
        let exact = self.key(page, bucket);
        if let Some(picture) = cache(cx).get(&exact) {
            return Some(picture.clone());
        }
        self.request(page, bucket, cx);
        let (path, modified) = (self.doc.path.clone(), self.modified);
        let cache = cache(cx);
        let closest = cache
            .keys()
            .filter(|k| k.path == path && k.modified == modified && k.page == page)
            .min_by_key(|k| k.width.abs_diff(bucket))
            .cloned()?;
        cache.peek(&closest).cloned()
    }

    fn request(&mut self, page: usize, bucket: u32, cx: &mut Context<Self>) {
        if !self.inflight.insert((page, bucket)) {
            return;
        }
        let path = self.doc.path.clone();
        let key = self.key(page, bucket);
        let task = cx.background_executor().spawn(async move {
            crate::platform::pdf::render_page(&path, page, bucket, MAX_HEIGHT_PX)
                .and_then(Picture::from_pixels)
        });
        cx.spawn(async move |this, cx| {
            let picture = task.await;
            this.update(cx, |this, cx| {
                this.inflight.remove(&(page, bucket));
                if let Some(picture) = picture {
                    let bytes = picture.byte_size();
                    for old in cache(cx).insert(key, picture, bytes) {
                        super::image::release(old.image, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn render_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = |text: String| div().px(px(4.)).child(SharedString::from(text));
        let button = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .px(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(gpui::white().opacity(0.15)))
                .child(text)
        };
        div()
            .absolute()
            .bottom(px(12.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("pdf-pill")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(12.))
                    .bg(gpui::black().opacity(0.7))
                    .text_color(gpui::white())
                    .text_size(px(12.))
                    .child(label(format!(
                        "{} / {}",
                        self.current_page(),
                        self.doc.info.page_count
                    )))
                    .child(
                        button("pdf-zoom-out", "−")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom(-1, cx))),
                    )
                    .child(label(format!("{}%", (ZOOMS[self.zoom] * 100.0).round())))
                    .child(
                        button("pdf-zoom-in", "+")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom(1, cx))),
                    )
                    .child(
                        button("pdf-zoom-fit", "Fit")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom(0, cx))),
                    ),
            )
    }
}

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (page_w, page_h) = self.page_size();
        let slot_h = page_h + PAGE_GAP;
        let row_w = (page_w + MARGIN).max(self.width);
        let bucket = bucket_for(page_w);
        let count = self.doc.info.page_count;
        let list = uniform_list(
            "pdf-pages",
            count,
            cx.processor(
                move |this: &mut PdfView, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let image = this.page_image(ix + 1, bucket, cx);
                            div()
                                .w(px(row_w))
                                .h(px(slot_h))
                                .flex()
                                .justify_center()
                                .pt(px(PAGE_GAP / 2.0))
                                .child(
                                    div()
                                        .w(px(page_w))
                                        .h(px(page_h))
                                        .bg(gpui::white())
                                        .shadow_sm()
                                        .children(image.map(|p| {
                                            img(p.image).object_fit(ObjectFit::Fill).size_full()
                                        })),
                                )
                                .into_any_element()
                        })
                        .collect()
                },
            ),
        )
        .when(ZOOMS[self.zoom] > 1.0, |l| {
            l.with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        })
        .track_scroll(self.scroll.clone())
        .size_full();
        div()
            .id("pdf-view")
            .relative()
            .size_full()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(theme.text.opacity(0.06))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .child(list)
            .child(self.render_pill(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        assert_eq!(bucket_for(300.0), 700);
        assert_eq!(bucket_for(350.0), 700);
        assert_eq!(bucket_for(351.0), 1000);
        assert_eq!(bucket_for(900.0), 2000);
        assert_eq!(bucket_for(5000.0), 2800);
    }

    #[test]
    fn current_pages() {
        // Slots of 100 pt: the probe point is 40 pt below the top.
        assert_eq!(current_page(0.0, 100.0, 10), 1);
        assert_eq!(current_page(59.0, 100.0, 10), 1);
        assert_eq!(current_page(60.0, 100.0, 10), 2);
        assert_eq!(current_page(10_000.0, 100.0, 10), 10);
        assert_eq!(current_page(0.0, 0.0, 10), 1);
    }
}
