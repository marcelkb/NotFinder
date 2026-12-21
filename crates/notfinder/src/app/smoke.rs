//! A keyboard smoke test for development and for agents that can't click:
//!
//! ```sh
//! NF_SMOKE_KEYS="down,down,shift-down,cmd-a,cmd-t,ctrl-tab,cmd-w" cargo run -- ~/Documents
//! ```
//!
//! After the window opens, each keystroke (GPUI syntax) is dispatched to the
//! main window like a real key press, the workspace state is logged
//! (`Workspace::debug_state`), and the app quits at the end. Set
//! `NF_SMOKE_DELAY_MS` to wait longer between keys (default 300). A step
//! `size:700x500` resizes the window instead of pressing a key;
//! `action:file::NewFolder` dispatches an action by name,
//! `action:sort-menu` / `action:view-menu` open the toolbar's menus, and
//! `click:x:y` and `dblclick:x:y` click at a point of the window (in
//! points, from its top left; right clicks can't be simulated, use
//! `action:file::ShowContextMenu`). `f19` is bound to nothing, so it
//! works as a pause.

use std::time::Duration;

use gpui::{App, AppContext, Keystroke};

use crate::workspace::Workspace;

pub fn run_if_requested(cx: &mut App) {
    let Ok(keys) = std::env::var("NF_SMOKE_KEYS") else {
        return;
    };
    let delay = std::env::var("NF_SMOKE_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(1000))
            .await;
        let Some(window) = cx.update(|cx| cx.windows().first().copied()).ok().flatten() else {
            log::error!("smoke test: no window");
            return;
        };
        let log_state = |label: &str, cx: &mut gpui::AsyncApp| {
            let state = window
                .downcast::<Workspace>()
                .and_then(|ws| ws.read_with(cx, |ws, cx| ws.debug_state(cx)).ok())
                .unwrap_or_default();
            log::info!("smoke {label}: {state}");
        };
        log_state("start", cx);
        for key in keys.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            if key.starts_with("action:") {
                cx.update_window(window, |_, window, cx| {
                    if let Some(action) = parse_action(key, cx) {
                        window.dispatch_action(action, cx);
                    }
                })
                .ok();
            } else if let Some((clicks, (x, y))) = parse_click(key) {
                // Sent outside the GPUI update: AppKit hands it to GPUI at once.
                let view = cx
                    .update_window(window, |_, window, _| crate::ops::ns_view(window))
                    .ok()
                    .flatten();
                if let Some(view) = view {
                    // SAFETY: the main window's own view, on the main thread.
                    unsafe { crate::platform::synthetic::click(view, x, y, clicks) };
                }
            } else if let Some(size) = parse_size(key) {
                // "size:700x500" resizes the window (narrow-pane layouts).
                cx.update_window(window, |_, window, _| window.resize(size))
                    .ok();
                // AppKit applies the new size asynchronously.
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            } else {
                let Ok(keystroke) = Keystroke::parse(key) else {
                    log::error!("smoke test: bad keystroke {key:?}");
                    continue;
                };
                cx.update_window(window, |_, window, cx| {
                    window.dispatch_keystroke(keystroke, cx);
                })
                .ok();
            }
            redraw_even_if_hidden(window, cx).await;
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            log_state(key, cx);
        }
        cx.update(|cx| cx.quit()).ok();
    })
    .detach();
}

/// `action:<name>` → the action to dispatch: a registered action by its
/// name (`file::NewFolder`), or `sort-menu` / `view-menu` for the toolbar's
/// menus (opened near the top right of the window).
fn parse_action(key: &str, cx: &App) -> Option<Box<dyn gpui::Action>> {
    let name = key.strip_prefix("action:")?;
    let position = gpui::point(gpui::px(800.), gpui::px(80.));
    match name {
        "sort-menu" => Some(Box::new(crate::actions::listing::ShowSortMenu { position })),
        "view-menu" => Some(Box::new(crate::actions::listing::ShowViewMenu { position })),
        _ => cx
            .build_action(name, None)
            .map_err(|e| log::error!("smoke test: action {name:?}: {e}"))
            .ok(),
    }
}

/// `click:x:y`, `dblclick:x:y` → the number of clicks and where (window
/// points from the top left).
fn parse_click(key: &str) -> Option<(isize, (f64, f64))> {
    let mut parts = key.split(':');
    let clicks = match parts.next()? {
        "click" => 1,
        "dblclick" => 2,
        _ => return None,
    };
    let x = parts.next()?.trim().parse().ok()?;
    let y = parts.next()?.trim().parse().ok()?;
    Some((clicks, (x, y)))
}

/// `size:WxH` → a window content size.
fn parse_size(key: &str) -> Option<gpui::Size<gpui::Pixels>> {
    let (w, h) = key.strip_prefix("size:")?.split_once('x')?;
    Some(gpui::size(
        gpui::px(w.parse().ok()?),
        gpui::px(h.parse().ok()?),
    ))
}

/// macOS stops drawing windows that are covered or behind a locked screen,
/// so screenshots taken during a smoke run would show the first frame only.
/// Nudging the window size by a pixel and back makes AppKit redraw it.
async fn redraw_even_if_hidden(window: gpui::AnyWindowHandle, cx: &mut gpui::AsyncApp) {
    let Ok(original) = cx.update_window(window, |_, window, _| window.viewport_size()) else {
        return;
    };
    let nudged = gpui::size(original.width + gpui::px(1.), original.height);
    for size in [nudged, original] {
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
        cx.update_window(window, |_, window, _| window.resize(size))
            .ok();
    }
}
