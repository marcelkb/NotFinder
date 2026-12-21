//! Rendering the workspace (spec 10 "Region layout"): title strip, main row
//! (sidebar | canvas | right panel, with the toast column — toasts above
//! the job progress panel — in its bottom-right corner), status bar,
//! terminal bar, overlay layer. The canvas
//! holds one or two panes with a divider and, while a tab is dragged, the
//! split zone (spec 11).

use std::time::Instant;

use gpui::{
    div, prelude::*, px, relative, AnyElement, ClickEvent, Context, DragMoveEvent, Entity,
    IntoElement, Render, Window,
};

use super::Workspace;
use crate::pane::split::{self, DividerDrag, NoDragView, TabDrag, DIVIDER_WIDTH};
use crate::pane::Pane;
use crate::theme::ActiveTheme;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let canvas = self.render_canvas(window, cx);

        let right_panel = self.right_panel.clone().map(|panel| {
            div()
                .flex_none()
                .h_full()
                .bg(theme.sidebar)
                .border_l_1()
                .border_color(theme.border)
                .child(panel)
        });

        // The toast column floats in the main row's corner, so it stays above
        // the status bar and the terminal bar.
        let main_row = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .child(self.sidebar.clone())
            .child(canvas)
            .children(right_panel)
            .child(crate::toasts::column(&self.toasts, cx));

        let location = self.active_tab(cx).read(cx).location().clone();
        let terminal = crate::terminal_bar::is_enabled(cx).then(|| self.chrome.terminal.clone());
        let fps = super::fps::render(&mut self.chrome.fps, window, cx);
        let menu_bar = self.render_menu_bar(window, cx);

        // Focus is tracked below the title strip, not on the root: GPUI's
        // focus-on-click calls prevent_default, which on Windows swallows
        // the mouse-down on the strip, and the window could not be dragged.
        let body = div()
            .track_focus(&self.focus_handle)
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(main_row)
            .child(self.status_bar.clone())
            .children(terminal);

        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(px(13.))
            .child(crate::title_strip::render(&location, menu_bar, window, cx))
            .child(body)
            .children(fps)
            .children(self.render_overlay(cx));
        super::actions::register(root, cx)
    }
}

impl Workspace {
    fn render_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if !cx.has_active_drag() {
            self.chrome.split.tab_drag = false;
            self.chrome.split.divider_grab = None;
        }
        let now = Instant::now();
        let split = self.panes.len() > 1;
        let column = |ws: &Workspace, index: usize, pane: &Entity<Pane>| {
            let active = index == ws.active_pane;
            div()
                .h_full()
                .min_w_0()
                .flex()
                .flex_col()
                .when(split, |d| {
                    // The active pane's 2 px accent rule; transparent on the
                    // other pane so nothing shifts.
                    d.child(
                        div()
                            .flex_none()
                            .h(px(2.))
                            .w_full()
                            .when(active, |d| d.bg(theme.accent)),
                    )
                })
                .child(div().flex_1().min_h_0().w_full().child(pane.clone()))
        };

        let mut canvas = div()
            .id("canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .on_drag_move::<TabDrag>(cx.listener(|ws, _: &DragMoveEvent<TabDrag>, _, cx| {
                if !ws.chrome.split.tab_drag {
                    ws.chrome.split.tab_drag = true;
                    cx.notify();
                }
            }))
            .on_drag_move::<DividerDrag>(cx.listener(
                |ws, event: &DragMoveEvent<DividerDrag>, _, cx| {
                    let grab = ws.chrome.split.divider_grab.unwrap_or(DIVIDER_WIDTH / 2.);
                    let left = event.event.position.x - grab;
                    ws.chrome.split.ratio = split::ratio_for_divider(
                        f32::from(left),
                        f32::from(event.bounds.left()),
                        f32::from(event.bounds.size.width),
                    );
                    cx.notify();
                },
            ));

        if split {
            let share = self.chrome.split.left_share(now);
            canvas = canvas
                .child(
                    column(self, 0, &self.panes[0])
                        .flex_none()
                        .w(relative(share)),
                )
                .child(self.render_divider(cx))
                .child(column(self, 1, &self.panes[1]).flex_1());
        } else if let Some((share, anchored_right)) = self.chrome.split.survivor_share(now) {
            canvas = canvas.when(anchored_right, |d| d.justify_end()).child(
                column(self, 0, &self.panes[0])
                    .flex_none()
                    .w(relative(share)),
            );
        } else if let Some(pane) = self.panes.first() {
            canvas = canvas.child(column(self, 0, pane).flex_1());
        }
        if self.chrome.split.is_animating() {
            window.request_animation_frame();
        }

        if self.chrome.split.tab_drag && cx.has_active_drag() {
            let tint = theme.accent.opacity(0.2);
            let accent = theme.accent;
            canvas = canvas.child(
                div()
                    .id("split-zone")
                    .absolute()
                    .top(px(30.))
                    .right_0()
                    .bottom_0()
                    .w(relative(split::SPLIT_ZONE))
                    .border_l_2()
                    .border_color(theme.border)
                    .drag_over::<TabDrag>(move |s, _, _, _| s.bg(tint).border_color(accent))
                    .on_drop(cx.listener(|ws, drag: &TabDrag, window, cx| {
                        ws.chrome.split.tab_drag = false;
                        ws.split_with(drag, window, cx);
                    })),
            );
        }
        canvas.into_any_element()
    }

    /// The 6 px divider: drag to resize (0.2–0.8), double-click to reset.
    fn render_divider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dragging = self.chrome.split.divider_grab.is_some() && cx.has_active_drag();
        let workspace = cx.weak_entity();
        let hover = theme.hover;
        div()
            .id("split-divider")
            .flex_none()
            .w(DIVIDER_WIDTH)
            .h_full()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .when(dragging, |d| d.bg(theme.accent.opacity(0.13)))
            .when(!dragging, |d| d.hover(move |s| s.bg(hover)))
            .child(
                div()
                    .h_full()
                    .w(px(if dragging { 2. } else { 1. }))
                    .bg(if dragging {
                        theme.accent
                    } else {
                        theme.border_strong
                    }),
            )
            .on_drag(DividerDrag, move |_, offset, _, cx| {
                workspace
                    .update(cx, |ws, cx| {
                        ws.chrome.split.divider_grab = Some(offset.x);
                        cx.notify();
                    })
                    .ok();
                cx.new(|_| NoDragView)
            })
            .on_click(cx.listener(|ws, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    ws.chrome.split.ratio = split::DEFAULT_RATIO;
                    ws.save_session_now(cx, false);
                    cx.notify();
                }
            }))
    }
}
