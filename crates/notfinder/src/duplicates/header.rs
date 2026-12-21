//! The bar above the list (F29 "Header"): what was found or how far the
//! search is, folders that couldn't be read, Select Duplicates, Move to
//! Trash for the selection, and Search Again (Stop while searching).

use gpui::{div, prelude::*, px, ClickEvent, Context, Hsla, IntoElement, SharedString, Window};
use nf_core::duplicates::{totals, Phase};
use nf_core::format::{format_count, format_size};

use super::store;
use super::view::DuplicatesView;
use crate::disk_usage::header::{ago, seconds};
use crate::theme::ActiveTheme;
use crate::ui::tooltip;

/// The summary keeps at least this width (px) before the buttons wrap.
const SUMMARY_MIN: f32 = 220.0;

pub(super) fn render(
    view: &DuplicatesView,
    _window: &mut Window,
    cx: &mut Context<DuplicatesView>,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let running = view.search.is_running();
    let progress = view.search.progress();
    let changed = !running && store::is_changed(view.search.root(), cx);
    let has_sets = !view.sets.is_empty();
    let selected = view.selected.len();

    let button = |id: &'static str, label: SharedString, color: Hsla| {
        let hover = theme.hover;
        div()
            .id(id)
            .flex_none()
            .px(px(10.))
            .h(px(22.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border_strong)
            .text_size(px(12.))
            .text_color(color)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(label)
    };

    let select = button(
        "duplicates-select",
        "Select Duplicates ▾".into(),
        theme.text,
    )
    .tooltip(tooltip("Keep one copy of each file and select the others"))
    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
        this.show_select_menu(event.position(), window, cx)
    }));

    let trash = button(
        "duplicates-trash",
        format!(
            "Move {} to Trash · {}",
            nf_core::format::group_thousands(selected as u64),
            format_size(view.selected_bytes)
        )
        .into(),
        theme.error,
    )
    .tooltip(tooltip("Move the selected copies to the Trash"))
    .on_click(cx.listener(|this, _, window, cx| this.trash_selection(window, cx)));

    let again = button(
        "duplicates-again",
        if running { "Stop" } else { "Search Again" }.into(),
        theme.text,
    )
    .tooltip(tooltip(if running {
        "Stop searching"
    } else {
        "Search this folder again"
    }))
    .on_click(cx.listener(move |this, _, _, cx| {
        if running {
            this.stop(cx)
        } else {
            this.search_again(cx)
        }
    }));

    // In a narrow pane the buttons wrap under the summary.
    let buttons = div()
        .flex_none()
        .max_w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.))
        .when(has_sets, |d| d.child(select))
        .when(selected > 0, |d| d.child(trash))
        .child(again);
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(10.))
        .gap_y(px(6.))
        .px(px(10.))
        .py(px(6.))
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(12.))
        .child(
            div()
                .flex_1()
                .min_w(px(SUMMARY_MIN))
                .truncate()
                .text_color(theme.text_muted)
                .child(summary(view)),
        )
        .when(progress.unreadable > 0, |d| {
            d.child(
                div()
                    .id("duplicates-unreadable")
                    .flex_none()
                    .text_color(theme.accent)
                    .child(format!(
                        "{} not readable",
                        format_count(progress.unreadable as usize, "folder", "folders")
                    ))
                    .when_else(
                        cfg!(target_os = "macos"),
                        |d| {
                            d.cursor_pointer()
                                .tooltip(tooltip(
                                    "macOS keeps these folders private. Give NotFinder Full \
                                     Disk Access in System Settings to search them, then search again.",
                                ))
                                .on_click(|_, _, cx| crate::disk_usage::header::open_full_disk_access(cx))
                        },
                        |d| {
                            d.tooltip(tooltip(
                                "Windows doesn't let NotFinder read these folders: they \
                                 belong to another user or the system.",
                            ))
                        },
                    )
            )
        })
        .when(changed, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child("Changed since the search"),
            )
        })
        .child(buttons)
}

/// "63 sets · 142 files · 4.3 GB could be freed · searched 2 min ago in
/// 8.1 s", or the progress.
fn summary(view: &DuplicatesView) -> SharedString {
    let search = &view.search;
    let p = search.progress();
    let found = totals(&view.sets);
    let found_text = format!(
        "{} · {} · {} could be freed",
        format_count(found.sets, "set", "sets"),
        format_count(found.files, "file", "files"),
        format_size(found.wasted)
    );
    match search.phase() {
        Phase::Listing => format!(
            "Looking for files… {}",
            format_count(p.files as usize, "file", "files")
        )
        .into(),
        Phase::Comparing => {
            let mut text = format!(
                "Comparing… {} of {}",
                format_size(p.compared),
                format_size(p.to_compare)
            );
            if found.sets > 0 {
                text.push_str(&format!(
                    " · {} found",
                    format_count(found.sets, "set", "sets")
                ));
            }
            text.into()
        }
        Phase::Failed(reason) => format!("Couldn't search: {reason}").into(),
        Phase::Cancelled if found.sets > 0 => format!("{found_text} · search stopped").into(),
        Phase::Cancelled => "Search stopped".into(),
        Phase::Done => {
            let when = format!(
                "searched {} in {}",
                ago(search.started().elapsed()),
                seconds(search.duration().unwrap_or_default())
            );
            if found.sets > 0 {
                format!("{found_text} · {when}").into()
            } else if search.removed_count() > 0 {
                format!("No duplicates left · {when}").into()
            } else {
                format!(
                    "No duplicates among {} · {when}",
                    format_count(p.files as usize, "file", "files")
                )
                .into()
            }
        }
    }
}
