//! The inspector's Information section (spec 32 §6, spec 29): rows
//! gathered once per path in the background, only while the section is
//! visible, cached with a size + modification-time fingerprint.
//!
//! [`gather`] is shared with the Get Info card (decision 8: one model).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{div, prelude::*, px, Context, IntoElement, Render, SharedString, Task, Window};
use nf_core::info::{ColorModel, Fingerprint, ImageProps, ItemInfo, Signature};

use super::cache::Lru;
use crate::theme::{ActiveTheme, Colors};

/// Everything about `path` except the owner name and folder totals:
/// `stat`, the image header (ImageIO) and the code signature (`codesign`).
/// Blocking.
pub fn gather(path: &Path) -> ItemInfo {
    let mut info = ItemInfo::basic(path);
    if info.wants_image_props() {
        info.image = crate::platform::image_props::image_header(path).map(|h| ImageProps {
            width: h.width,
            height: h.height,
            color: ColorModel::from_image_io(&h.color_model, h.has_alpha),
        });
    }
    if info.wants_signature() {
        info.signature = crate::platform::tools::codesign_details(path)
            .and_then(|(text, ok)| Signature::from_codesign(&text, ok, info.is_app()));
    }
    info
}

/// Label / value rows: a dim fixed-width label and a truncated value.
pub fn rows(rows: &[(&'static str, String)], label_width: f32, theme: &Colors) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_size(px(12.))
        .children(rows.iter().map(|(label, value)| {
            div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .w(px(label_width))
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
}

pub struct InfoPanel {
    wanted: Option<(PathBuf, Fingerprint)>,
    info: Option<Arc<ItemInfo>>,
    cache: Lru<PathBuf, (Fingerprint, Arc<ItemInfo>)>,
    task: Option<Task<()>>,
}

impl InfoPanel {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        InfoPanel {
            wanted: None,
            info: None,
            cache: Lru::new(256, usize::MAX),
            task: None,
        }
    }

    /// Show the information of `path` (with the listing's fingerprint), or
    /// stop following when `None` (section hidden).
    pub fn set_subject(&mut self, subject: Option<(PathBuf, Fingerprint)>, cx: &mut Context<Self>) {
        if self.wanted == subject {
            return;
        }
        self.wanted = subject.clone();
        self.task = None;
        let Some((path, fingerprint)) = subject else {
            return;
        };
        if let Some((cached_fp, info)) = self.cache.get(&path) {
            if *cached_fp == fingerprint {
                self.info = Some(info.clone());
                cx.notify();
                return;
            }
        }
        self.info = None;
        let gather_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { gather(&gather_path) });
        self.task = Some(cx.spawn(async move |this, cx| {
            let info = Arc::new(task.await);
            this.update(cx, |this, cx| {
                this.cache
                    .insert(path.clone(), (fingerprint, info.clone()), 1);
                if this.wanted.as_ref().is_some_and(|(p, _)| *p == path) {
                    this.info = Some(info);
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Forget a cached entry (in-place edits by NotFinder).
    #[allow(dead_code)] // image tools call this after editing a file
    pub fn invalidate(&mut self, path: &Path) {
        self.cache.remove(&path.to_path_buf());
    }
}

impl Render for InfoPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = match &self.info {
            Some(info) => rows(&info.inspector_rows(), 84., &theme).into_any_element(),
            None => div()
                .text_size(px(12.))
                .text_color(theme.text_dim)
                .child("Loading…")
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("INFORMATION"),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathers_a_signed_binary() {
        let info = gather(Path::new("/bin/ls"));
        assert!(info.exists);
        assert!(matches!(info.signature, Some(Signature::Authority(_))));
        assert_eq!(info.image, None);
    }
}
