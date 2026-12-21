//! The 34 px strip at the top of the window behind the traffic lights
//! (spec 10 "Custom titlebar strip", spec 40 F20).
//!
//! It shows the active tab's full path, centred and dim, shortened from
//! the start (`…/src/app`) when it doesn't fit. Clicking the path copies
//! the whole path and shows a "Copied" badge for 1.5 s. Double-clicking
//! anywhere performs the system's title-bar action (zoom or minimise).
//! Dragging the strip moves the window (handled by macOS).
//!
//! Elsewhere the system draws no title bar around a transparent one: the
//! strip is the window's drag area and carries minimize, maximize and
//! close at its right end, which the system handles as its own buttons
//! (GPUI's window control areas).

use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, App, ClipboardItem, Global, IntoElement, ParentElement, Pixels,
    SharedString, Styled, TextRun, Window, WindowControlArea,
};

use crate::pane::TabLocation;
use crate::theme::ActiveTheme;

pub const HEIGHT: Pixels = px(34.);
/// Whether the strip draws the window's buttons (the system doesn't).
const DRAWS_WINDOW_BUTTONS: bool = !cfg!(target_os = "macos");
/// Width of one drawn window button.
const BUTTON_WIDTH: f32 = 46.0;
/// Room kept clear on each side on macOS (the traffic lights on the left).
const SIDE_PADDING: f32 = 80.0;
/// Room for the "Copied" badge next to the path.
const BADGE_ROOM: f32 = 64.0;
const FONT_SIZE: Pixels = px(12.);
const BADGE_TIME: Duration = Duration::from_millis(1500);

/// When the path was last copied (the badge shows until 1.5 s later).
#[derive(Default)]
struct CopiedBadge(Option<Instant>);

impl Global for CopiedBadge {}

/// The text the strip shows for a location: the full path, a remote
/// folder's URL, a results tab's title, the folder shown by Disk Usage or
/// searched for duplicates; nothing for Settings.
pub fn title_text(location: &TabLocation) -> Option<String> {
    match location {
        TabLocation::Local(path) => Some(path.display().to_string()),
        TabLocation::DiskUsage(place) => Some(format!("Disk Usage: {}", place.path.display())),
        TabLocation::Duplicates(root) => Some(format!("Duplicates: {}", root.display())),
        TabLocation::Remote(remote) => Some(remote.vfs.display_url(&remote.path)),
        TabLocation::SearchResults(query) if query.find.is_some() => {
            Some(format!("Find Files in {}", query.find.as_ref()?.folder()))
        }
        TabLocation::SearchResults(_) | TabLocation::Recents | TabLocation::Trash => {
            Some(location.title(""))
        }
        TabLocation::Settings => None,
    }
}

/// Shorten `full` by dropping leading folders until `fits` accepts it:
/// `…/crates/app`. The last component always stays (the view clips it if
/// even that is too long). A URL's `scheme://host` part is never cut into:
/// it is dropped as a whole.
pub fn shorten(full: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(full) {
        return full.to_string();
    }
    let path = match full.find("://") {
        Some(scheme) => {
            let after = scheme + 3;
            full[after..]
                .find('/')
                .map(|slash| &full[after + slash..])
                .unwrap_or("")
        }
        None => full,
    };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return full.to_string();
    }
    for start in 0..parts.len() {
        let candidate = format!("…/{}", parts[start..].join("/"));
        if fits(&candidate) {
            return candidate;
        }
    }
    format!("…/{}", parts[parts.len() - 1])
}

fn copy_path(full: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(full.to_string()));
    let now = Instant::now();
    cx.set_global(CopiedBadge(Some(now)));
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(BADGE_TIME).await;
        cx.update(|cx| {
            // A newer copy restarted the badge: leave it to its own timer.
            if cx.try_global::<CopiedBadge>().and_then(|b| b.0) == Some(now) {
                cx.set_global(CopiedBadge(None));
                cx.refresh_windows();
            }
        })
        .ok();
    })
    .detach();
}

fn badge_visible(cx: &App) -> bool {
    cx.try_global::<CopiedBadge>()
        .and_then(|b| b.0)
        .is_some_and(|at| at.elapsed() < BADGE_TIME)
}

/// Room kept clear at the left and right end: elsewhere the menu bar
/// (`menu_width` wide) and the three window buttons.
fn side_room(menu_width: f32) -> (f32, f32) {
    if DRAWS_WINDOW_BUTTONS {
        (menu_width + 8.0, 3.0 * BUTTON_WIDTH)
    } else {
        (SIDE_PADDING, SIDE_PADDING)
    }
}

/// `menu_bar`: the drawn menu bar and its width (off macOS).
pub fn render(
    location: &TabLocation,
    menu_bar: Option<(gpui::AnyElement, f32)>,
    window: &mut Window,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let (menus, menu_width) = menu_bar.unzip();
    let (left_room, right_room) = side_room(menu_width.unwrap_or(0.));
    let full = title_text(location);
    let shown = full.as_ref().map(|full| {
        let available =
            f32::from(window.viewport_size().width) - left_room - right_room - BADGE_ROOM;
        let font = window.text_style().font();
        let color = theme.text_dim;
        let text_system = window.text_system().clone();
        let fits = |text: &str| {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = text_system.shape_line(text.to_string().into(), FONT_SIZE, &[run], None);
            f32::from(line.width) <= available
        };
        SharedString::from(shorten(full, fits))
    });
    let path = full.zip(shown).map(|(full, shown)| {
        let bright = theme.text_muted;
        div()
            .id("title-path")
            // Off macOS the strip is a drag area: without this a click on
            // the path would move the window instead of copying.
            .when(DRAWS_WINDOW_BUTTONS, |d| d.occlude())
            .min_w_0()
            .truncate()
            .cursor_pointer()
            .text_color(theme.text_dim)
            .hover(move |s| s.text_color(bright))
            .tooltip(crate::ui::tooltip("Click to copy path"))
            .child(shown)
            .on_click(move |event, _, cx| {
                // The second click of a double-click is the title-bar action.
                if event.click_count() == 1 {
                    copy_path(&full, cx);
                }
            })
    });
    let badge = badge_visible(cx).then(|| {
        div()
            .flex_none()
            .px(px(6.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(theme.accent_tint)
            .text_color(theme.text)
            .text_size(px(11.))
            .child("Copied")
    });
    let buttons = DRAWS_WINDOW_BUTTONS.then(|| window_buttons(window, cx));
    div()
        .id("title-strip")
        .relative()
        .flex_none()
        .h(HEIGHT)
        .w_full()
        .pl(px(left_room))
        .pr(px(right_room))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .bg(theme.title_strip)
        .text_size(FONT_SIZE)
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
        .when(DRAWS_WINDOW_BUTTONS, |d| {
            d.window_control_area(WindowControlArea::Drag)
        })
        .children(menus)
        .children(path)
        .children(badge)
        .children(buttons)
}

/// Minimize, maximize (restore when maximized) and close, at the strip's
/// right end. The system acts on them: they only need to be there, above
/// the drag area (GPUI reports the first control area under the mouse,
/// and the strip's comes first unless the button blocks it).
fn window_buttons(window: &Window, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let maximize = if window.is_maximized() { "❐" } else { "□" };
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea| {
        let hover = if area == WindowControlArea::Close {
            (gpui::rgb(0xC42B1C).into(), gpui::white())
        } else {
            (theme.hover, theme.text)
        };
        div()
            .id(id)
            .w(px(BUTTON_WIDTH))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.text_muted)
            .hover(move |s| s.bg(hover.0).text_color(hover.1))
            // Hides the strip's drag area below, so the system sees a button.
            .occlude()
            .window_control_area(area)
            .child(glyph)
    };
    div()
        .absolute()
        .top_0()
        .right_0()
        .h_full()
        .flex()
        .flex_row()
        .child(button("window-minimize", "—", WindowControlArea::Min))
        .child(button("window-maximize", maximize, WindowControlArea::Max))
        .child(button("window-close", "✕", WindowControlArea::Close))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(n: usize) -> impl Fn(&str) -> bool {
        move |s: &str| s.chars().count() <= n
    }

    #[test]
    fn local_title_is_the_plain_path() {
        assert_eq!(
            title_text(&TabLocation::local("/Users/me/Code")).as_deref(),
            Some("/Users/me/Code")
        );
        assert_eq!(title_text(&TabLocation::Settings), None);
    }

    #[test]
    fn shortening_drops_leading_folders() {
        let path = "/Users/me/Code/notfinder/crates/app";
        assert_eq!(shorten(path, budget(100)), path);
        assert_eq!(shorten(path, budget(25)), "…/notfinder/crates/app");
        assert_eq!(shorten(path, budget(3)), "…/app");
    }

    #[test]
    fn urls_are_never_cut_inside_the_scheme() {
        let url = "sftp://deploy@example.com:2222/srv/www";
        assert_eq!(shorten(url, budget(100)), url);
        assert_eq!(shorten(url, budget(12)), "…/srv/www");
        assert_eq!(shorten(url, budget(2)), "…/www");
        assert_eq!(shorten("sftp://host", budget(2)), "sftp://host");
    }
}
