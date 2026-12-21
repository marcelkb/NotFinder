//! Drawing the palette (spec 30 §3, §9, §12): input line, results (at
//! most 7 rows visible, then scrolling), footer hints, and the ⌘K panel
//! below the panel's bottom-right corner.

use crate::keymap::keystroke::display;
use std::ops::Range;

use gpui::{
    div, img, prelude::*, px, relative, AnyElement, Context, FontWeight, HighlightStyle, Hsla,
    IntoElement, MouseButton, Render, SharedString, StyledText, Window,
};

use super::index_service::{status, IndexStatus};
use super::rows::{Row, RowKind};
use super::Palette;
use crate::theme::{ActiveTheme, Colors};

const WIDTH: f32 = 680.;
const ROW_HEIGHT: f32 = 26.;
const VISIBLE_ROWS: usize = 7;
const ACTIONS_WIDTH: f32 = 240.;

fn highlighted(text: &str, ranges: &[Range<usize>], accent: Hsla) -> StyledText {
    let style = HighlightStyle {
        color: Some(accent),
        font_weight: Some(FontWeight::BOLD),
        ..Default::default()
    };
    let ranges: Vec<(Range<usize>, HighlightStyle)> = ranges
        .iter()
        .filter(|r| {
            r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
        })
        .map(|r| (r.clone(), style))
        .collect();
    StyledText::new(SharedString::from(text.to_string())).with_highlights(ranges)
}

/// A key cap and its label for the footer.
fn hint(
    key: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Colors,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .px(px(4.))
                .rounded(px(3.))
                .bg(theme.hover)
                .text_color(theme.text_dim)
                .child(key.into()),
        )
        .child(div().text_color(theme.text_dim).child(label.into()))
}

impl Palette {
    fn row_icon(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let slot = div()
            .flex_none()
            .w(px(18.))
            .flex()
            .items_center()
            .justify_center();
        let image = match (&row.kind, &row.path) {
            (RowKind::Command(super::rows::Command::Settings), _) => {
                return slot.child("⚙").into_any_element();
            }
            (RowKind::Command(super::rows::Command::FindFiles), _) => {
                return slot.child("⌕").into_any_element();
            }
            (RowKind::Command(super::rows::Command::DiskUsage), _) => {
                let color = cx.theme().text_muted;
                return slot
                    .child(crate::ui::glyphs::glyph(
                        crate::ui::glyphs::Glyph::DiskUsage,
                        14.,
                        color,
                    ))
                    .into_any_element();
            }
            (RowKind::Command(super::rows::Command::Trash), _) => {
                let color = cx.theme().text_muted;
                return slot
                    .child(crate::ui::glyphs::glyph(
                        crate::ui::glyphs::Glyph::Trash,
                        14.,
                        color,
                    ))
                    .into_any_element();
            }
            (RowKind::Command(super::rows::Command::Duplicates), _) => {
                let color = cx.theme().text_muted;
                return slot
                    .child(crate::ui::glyphs::glyph(
                        crate::ui::glyphs::Glyph::Duplicates,
                        14.,
                        color,
                    ))
                    .into_any_element();
            }
            (RowKind::Command(_), _) => crate::icons::folder_icon(cx),
            (RowKind::Folder | RowKind::File, Some(path)) => {
                // Packages are File rows (rows.rs) but keep their own icon.
                let package = row.kind == RowKind::File && super::rows::is_package_name(&row.title);
                let is_dir = row.kind == RowKind::Folder || package;
                let mut entry = nf_core::Entry::synthetic(&row.title, is_dir);
                entry.path = path.clone();
                entry.is_package = package;
                crate::icons::entry_icon(&entry, true, cx)
            }
            _ => None,
        };
        match image {
            Some(image) => slot.child(img(image).size(px(16.))).into_any_element(),
            None => slot.into_any_element(),
        }
    }

    fn render_row(
        &self,
        ix: usize,
        row: &Row,
        theme: &Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = ix == self.selected;
        let hover = theme.row_hover;
        let icon = self.row_icon(row, cx);
        div()
            .id(("palette-row", ix))
            .h(px(ROW_HEIGHT))
            .flex_none()
            .w_full()
            .px(px(10.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .when(selected, |d| d.bg(theme.row_selected))
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .cursor_pointer()
            .child(icon)
            .child(
                div()
                    .flex_none()
                    .max_w(px(320.))
                    .truncate()
                    .text_size(px(13.))
                    .text_color(theme.text)
                    .child(highlighted(&row.title, &row.title_highlights, theme.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(highlighted(
                        &row.subtitle,
                        &row.subtitle_highlights,
                        theme.accent,
                    )),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
            .into_any_element()
    }

    fn render_results(&self, theme: &Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.rows.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.render_row(ix, row, theme, cx))
            .collect();
        let visible = self.rows.len().min(VISIBLE_ROWS) as f32 * ROW_HEIGHT;
        let thumb = (self.rows.len() > VISIBLE_ROWS).then(|| {
            let content = self.rows.len() as f32 * ROW_HEIGHT;
            let height = (visible * visible / content).max(18.);
            let scrolled = -f32::from(self.scroll.offset().y);
            let top = scrolled / (content - visible).max(1.) * (visible - height);
            div()
                .absolute()
                .right(px(2.))
                .top(px(top.clamp(0., visible - height)))
                .w(px(4.))
                .h(px(height))
                .rounded(px(2.))
                .bg(theme.scrollbar_thumb)
        });
        Some(
            div()
                .relative()
                .w_full()
                .h(px(visible))
                .child(
                    div()
                        .id("palette-results")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                        .children(rows),
                )
                .children(thumb)
                .into_any_element(),
        )
    }

    fn render_footer(&self, theme: &Colors, cx: &Context<Self>) -> impl IntoElement {
        let row = self.selected_row();
        let enter = row.map(|r| r.enter_label()).unwrap_or("Open");
        let shows_file = row.is_some_and(|r| r.is_file());
        let has_actions = row.is_some_and(|r| !r.actions().is_empty());
        let all_results = !self.query.trim().is_empty() && !self.is_path_query();
        let state = match status(cx) {
            IndexStatus::Indexing => "Indexing…",
            IndexStatus::Partial => "Partial index",
            IndexStatus::Ready => "",
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(6.))
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.))
            .child(hint(display("enter"), enter, theme))
            .when(shows_file, |d| {
                d.child(hint(display("secondary-enter"), "Show in folder", theme))
            })
            .when(all_results, |d| {
                d.child(hint(display("shift-enter"), "All results", theme))
            })
            .when(has_actions, |d| {
                d.child(hint(display("secondary-k"), "Actions", theme))
            })
            .child(hint("↑↓", "Navigate", theme))
            .child(hint("esc", "Close", theme))
            .child(div().flex_1())
            .child(div().text_color(theme.text_dim).child(state))
    }

    fn render_actions(&self, theme: &Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.actions_open {
            return None;
        }
        let row = self.selected_row()?;
        let kind = row.kind.clone();
        let items = row.actions().into_iter().enumerate().map(|(i, action)| {
            let highlighted = i == self.action_ix;
            let hover = theme.row_hover;
            div()
                .id(("palette-action", i))
                .h(px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .text_size(px(13.))
                .text_color(theme.text)
                .cursor_pointer()
                .when(highlighted, |d| d.bg(theme.row_selected))
                .when(!highlighted, |d| d.hover(move |s| s.bg(hover)))
                .child(action.label(&kind))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                )
        });
        Some(
            div()
                .absolute()
                .right_0()
                .top(relative(1.))
                .mt(px(6.))
                .w(px(ACTIONS_WIDTH))
                .p(px(4.))
                .flex()
                .flex_col()
                .rounded(px(8.))
                .bg(theme.surface.opacity(0.97))
                .border_1()
                .border_color(theme.border_strong)
                .shadow_lg()
                .children(items)
                .into_any_element(),
        )
    }
}

impl Render for Palette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let opacity = crate::prefs::prefs(cx).palette.opacity as f32 / 100.;
        let input_line = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .text_size(px(16.))
                    .text_color(theme.accent)
                    .font_weight(FontWeight::BOLD)
                    .child("›"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(15.))
                    .child(self.input.clone()),
            );
        let results = self.render_results(&theme, cx);
        let has_results = results.is_some();
        let panel = div()
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(theme.surface.opacity(opacity))
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .overflow_hidden()
            .child(input_line)
            .when(has_results, |d| {
                d.child(div().h(px(1.)).w_full().bg(theme.border_strong))
            })
            .children(results)
            .child(self.render_footer(&theme, cx));
        let root = div()
            .id("palette")
            .key_context("Palette")
            .relative()
            .mt(px(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .children(self.render_actions(&theme, cx));
        self.register_keys(root, cx)
    }
}
