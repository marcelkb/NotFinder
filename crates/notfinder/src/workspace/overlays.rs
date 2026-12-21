//! The overlay layer above the main layout: command palette, dialogs,
//! context menus (spec 10 "Overlays and floating elements").
//!
//! An overlay is any entity implementing `gpui::ManagedView` (Render +
//! Focusable + EventEmitter<DismissEvent>). Show it with
//! [`Workspace::show_overlay`]; emitting `DismissEvent` closes it. Clicks on
//! the backdrop close it too, and focus returns to where it was.

use gpui::{
    anchored, deferred, div, prelude::*, px, AnyElement, AnyView, Context, DismissEvent, Entity,
    FocusHandle, Focusable, ManagedView, MouseButton, Pixels, Point, Subscription, Window,
};

use super::Workspace;
use crate::theme::ActiveTheme;

#[derive(Clone, Copy, Debug)]
pub enum Placement {
    /// Centered on a dimmed backdrop (dialogs).
    Modal,
    /// Near the top on a light backdrop (command palette).
    Top,
    /// At a point, kept inside the window, no dimming (context menus).
    At(Point<Pixels>),
}

pub struct Overlay {
    view: AnyView,
    placement: Placement,
    previous_focus: Option<FocusHandle>,
    _dismiss: Subscription,
}

/// Windows that show an overlay. Native views drawn over the window (the
/// media player of a preview) hide while one is open: they would cover it.
#[derive(Default)]
struct OpenOverlays(std::collections::HashSet<gpui::WindowId>);

impl gpui::Global for OpenOverlays {}

/// Whether `window` shows an overlay (palette, dialog, menu).
pub fn overlay_open_in(window: &Window, cx: &gpui::App) -> bool {
    cx.try_global::<OpenOverlays>()
        .is_some_and(|open| open.0.contains(&window.window_handle().window_id()))
}

fn note_overlay(window: &Window, open: bool, cx: &mut gpui::App) {
    let id = window.window_handle().window_id();
    let overlays = &mut cx.default_global::<OpenOverlays>().0;
    if open {
        overlays.insert(id);
    } else {
        overlays.remove(&id);
    }
}

impl Workspace {
    /// Show `view` above everything, replacing any open overlay.
    pub fn show_overlay<V: ManagedView>(
        &mut self,
        view: Entity<V>,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_focus = match self.overlay.take() {
            Some(old) => old.previous_focus,
            None => window.focused(cx),
        };
        let dismiss = cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| {
            this.dismiss_overlay(window, cx);
        });
        window.focus(&view.focus_handle(cx));
        note_overlay(window, true, cx);
        self.overlay = Some(Overlay {
            view: view.into(),
            placement,
            previous_focus,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    pub fn dismiss_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(overlay) = self.overlay.take() {
            note_overlay(window, false, cx);
            match overlay.previous_focus {
                Some(focus) => window.focus(&focus),
                None => self.active_pane().read(cx).focus_active(window, cx),
            }
            cx.notify();
        }
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }

    /// The entity shown as the overlay, if one is.
    pub(super) fn overlay_view_id(&self) -> Option<gpui::EntityId> {
        self.overlay
            .as_ref()
            .map(|overlay| overlay.view.entity_id())
    }

    pub(super) fn render_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let overlay = self.overlay.as_ref()?;
        let theme = cx.theme();
        let backdrop = match overlay.placement {
            Placement::Modal => Some(theme.modal_backdrop),
            Placement::Top => Some(theme.palette_backdrop),
            Placement::At(_) => None,
        };
        let content = div().occlude().child(overlay.view.clone());
        let layer = div()
            .id("overlay-backdrop")
            .absolute()
            .inset_0()
            .when_some(backdrop, |d, color| d.bg(color))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.dismiss_overlay(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.dismiss_overlay(window, cx)),
            );
        let layer = match overlay.placement {
            Placement::Modal => layer.flex().items_center().justify_center().child(content),
            Placement::Top => layer
                .flex()
                .flex_col()
                .items_center()
                .pt(px(80.))
                .child(content),
            Placement::At(position) => layer.child(
                anchored()
                    .position(position)
                    .snap_to_window()
                    .child(content),
            ),
        };
        Some(deferred(layer).with_priority(1).into_any_element())
    }
}
