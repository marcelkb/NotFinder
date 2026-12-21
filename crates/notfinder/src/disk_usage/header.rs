//! The bar above the map (F28 "Header"): Home / Macintosh HD, what the
//! shown folder holds or how far the scan is, folders that couldn't be
//! read, and Rescan (Stop while scanning). Below the map: the legend and
//! the item under the mouse.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{div, prelude::*, px, Context, IntoElement, SharedString, Window};
use nf_core::disk_usage::{Category, Item, Phase, TileKind};
use nf_core::format::{format_count, format_size};

use super::colors;
use super::store;
use super::view::DiskUsageView;
use crate::theme::ActiveTheme;
use crate::ui::tooltip;

/// Open System Settings › Privacy › Full Disk Access (macOS).
pub(crate) fn open_full_disk_access(cx: &mut gpui::App) {
    cx.background_executor()
        .spawn(async {
            std::process::Command::new("/usr/bin/open")
                .arg(FULL_DISK_ACCESS)
                .status()
                .ok();
        })
        .detach();
}

/// The Privacy & Security › Full Disk Access pane of System Settings.
const FULL_DISK_ACCESS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

pub(super) fn render(
    view: &DiskUsageView,
    _window: &mut Window,
    cx: &mut Context<DiskUsageView>,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let home = nf_core::places::home_dir();
    let disk = PathBuf::from("/");
    let boot = crate::sidebar::boot_volume_name(cx);
    let root = view.place.root.clone();
    let mut scopes = vec![(home.clone(), "Home".to_string()), (disk, boot)];
    if !scopes.iter().any(|(p, _)| *p == root) {
        scopes.push((root.clone(), nf_core::entry::display_name(&root)));
    }
    let switch = div()
        .flex()
        .flex_none()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .children(scopes.into_iter().enumerate().map(|(i, (path, label))| {
            let current = path == root;
            let hover = theme.hover;
            div()
                .id(("disk-usage-scope", i))
                .px(px(10.))
                .h(px(22.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .when(i > 0, |d| d.border_l_1().border_color(theme.border))
                .when(current, |d| {
                    d.bg(theme.accent_tint).text_color(theme.accent)
                })
                .when(!current, |d| {
                    d.cursor_pointer()
                        .text_color(theme.text_muted)
                        .hover(move |s| s.bg(hover))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.show_root(path.clone(), cx)))
        }));

    let running = view.scan.is_running();
    let button_label = if running { "Stop" } else { "Rescan" };
    let hover = theme.hover;
    let button = div()
        .id("disk-usage-rescan")
        .flex_none()
        .px(px(10.))
        .h(px(22.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border_strong)
        .text_size(px(12.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(button_label)
        .tooltip(tooltip(if running {
            "Stop scanning"
        } else {
            "Scan this folder again"
        }))
        .on_click(cx.listener(move |this, _, _, cx| {
            if running {
                this.stop(cx)
            } else {
                this.rescan(cx)
            }
        }));

    let unreadable = view
        .dir
        .map(|d| view.scan.tree().dir(d).unreadable_count)
        .unwrap_or(0);
    let changed = !running && store::is_changed(view.scan.root(), cx);
    let accent = theme.accent;
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(6.))
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(12.))
        .child(switch)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text_muted)
                .child(summary(view)),
        )
        .when(unreadable > 0, |d| {
            d.child(
                div()
                    .id("disk-usage-unreadable")
                    .flex_none()
                    .text_color(accent)
                    .child(format!(
                        "{} not readable",
                        format_count(unreadable as usize, "folder", "folders")
                    ))
                    .when_else(
                        cfg!(target_os = "macos"),
                        |d| {
                            d.cursor_pointer()
                                .tooltip(tooltip(
                                    "macOS keeps these folders private. Give NotFinder Full \
                                     Disk Access in System Settings to count them, then rescan.",
                                ))
                                .on_click(|_, _, cx| open_full_disk_access(cx))
                        },
                        |d| {
                            d.tooltip(tooltip(
                                "Windows doesn't let NotFinder read these folders: they \
                                 belong to another user or the system.",
                            ))
                        },
                    ),
            )
        })
        .when(changed, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child("Changed since the scan"),
            )
        })
        .child(button)
}

/// "412.3 GB in 1,234,567 files · scanned 2 min ago", or the progress.
fn summary(view: &DiskUsageView) -> SharedString {
    let scan = &view.scan;
    match scan.phase() {
        Phase::Running => {
            let p = scan.progress();
            format!(
                "Scanning… {} · {}",
                format_count(p.files as usize, "file", "files"),
                format_size(p.bytes)
            )
            .into()
        }
        Phase::Failed(reason) => format!("Couldn't scan: {reason}").into(),
        phase => {
            let Some(dir) = view.dir else {
                return SharedString::default();
            };
            let (bytes, files) = {
                let tree = scan.tree();
                let d = tree.dir(dir);
                (d.bytes, d.file_count)
            };
            let when = match phase {
                Phase::Cancelled => "scan stopped".to_string(),
                _ => {
                    let age = scan.started().elapsed();
                    let took = scan.duration().unwrap_or_default();
                    format!("scanned {} in {}", ago(age), seconds(took))
                }
            };
            format!(
                "{} in {} · {when}",
                format_size(bytes),
                format_count(files as usize, "file", "files")
            )
            .into()
        }
    }
}

/// "just now", "5 min ago", "2 h ago".
pub(crate) fn ago(age: Duration) -> String {
    let secs = age.as_secs();
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", secs / 60),
        _ => format!("{} h ago", secs / 3600),
    }
}

/// "0.4 s", "12 s".
pub(crate) fn seconds(took: Duration) -> String {
    let s = took.as_secs_f32();
    if s < 10.0 {
        format!("{s:.1} s")
    } else {
        format!("{} s", s.round() as u64)
    }
}

/// The legend, and on the right the item under the mouse.
pub(super) fn legend(view: &DiskUsageView, cx: &mut Context<DiskUsageView>) -> impl IntoElement {
    let theme = cx.theme().clone();
    let dark = theme.is_dark;
    let keys = Category::ALL.into_iter().map(|c| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(div().size(px(9.)).rounded(px(2.)).bg(colors::fill(c, dark)))
            .child(c.label())
    });
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(10.))
        .py(px(5.))
        .text_size(px(11.))
        .text_color(theme.text_muted)
        .child(
            div()
                .flex()
                .flex_wrap()
                .flex_1()
                .min_w_0()
                .gap_x(px(10.))
                .gap_y(px(2.))
                .children(keys),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(420.))
                .truncate()
                .text_right()
                .child(hovered_text(view)),
        )
}

/// "Library/Caches — 22.1 GB" for the tile under the mouse.
fn hovered_text(view: &DiskUsageView) -> SharedString {
    let map = view.map.borrow();
    let Some(index) = view.hovered else {
        return SharedString::default();
    };
    let (Some(tile), Some((name, bytes))) = (map.tile(index), map.label(index)) else {
        return SharedString::default();
    };
    let shown = match tile.kind {
        TileKind::Item(item) => {
            let tree = view.scan.tree();
            let path = tree.item_path(item);
            let rel = relative(&path, &view.place.path);
            let suffix = match item {
                Item::Dir(d) if tree.dir(d).is_package() => "",
                Item::Dir(_) => "/",
                Item::File { .. } => "",
            };
            format!("{rel}{suffix}")
        }
        _ => name.to_string(),
    };
    format!("{shown} — {bytes}").into()
}

fn relative(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_and_durations() {
        assert_eq!(ago(Duration::from_secs(5)), "just now");
        assert_eq!(ago(Duration::from_secs(130)), "2 min ago");
        assert_eq!(ago(Duration::from_secs(7300)), "2 h ago");
        assert_eq!(seconds(Duration::from_millis(420)), "0.4 s");
        assert_eq!(seconds(Duration::from_millis(12_400)), "12 s");
    }

    #[test]
    fn hovered_paths_are_relative() {
        assert_eq!(
            relative(Path::new("/u/me/Library/Caches"), Path::new("/u/me")),
            "Library/Caches"
        );
        assert_eq!(relative(Path::new("/x"), Path::new("/u")), "/x");
    }
}
