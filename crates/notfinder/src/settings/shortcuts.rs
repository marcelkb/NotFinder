//! The keyboard shortcut reference (F1; docs/specs/35-keybindings.md §9):
//! a modal card listing every bound browser action with its current
//! keystroke plus the fixed keys, filterable.
//!
//! The workspace shows it through [`register`]; the status bar's
//! "F1 · Shortcuts" dispatches `actions::help::ShowShortcuts`.

use gpui::{
    div, prelude::*, px, App, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, IntoElement, KeyDownEvent, Render, SharedString, Stateful, Subscription,
    Window,
};

use crate::actions::help;
use crate::keymap::keystroke::{in_prose, Secondary};
use crate::keymap::registry::KeyContext;
use crate::keymap::store::KeymapFile;
use crate::keymap::{self, keystroke, KeyAction, KeymapGlobal};
use crate::theme::ActiveTheme;
use crate::ui::{TextInput, TextInputEvent};
use crate::workspace::{overlays::Placement, Workspace};

/// One line of the reference: what it does and its keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    pub keys: String,
}

/// Every bound browser action and the fixed keys, sorted by description.
pub fn lines(registry: &[KeyAction], file: &KeymapFile, return_opens_items: bool) -> Vec<Line> {
    let mut out: Vec<Line> = registry
        .iter()
        .filter(|a| a.context == KeyContext::Browser)
        .filter_map(|a| {
            let keys = keymap::effective(a, file);
            (!keys.is_empty()).then(|| Line {
                label: a.label.to_string(),
                keys: keys
                    .iter()
                    .map(|k| keystroke::display(k))
                    .collect::<Vec<_>>()
                    .join(" / "),
            })
        })
        .collect();
    let enter = if return_opens_items {
        "Open the selection"
    } else {
        "Rename"
    };
    let shift = match Secondary::HERE {
        Secondary::Cmd => "⇧",
        Secondary::Ctrl => "Shift",
    };
    let fixed = [
        ("Move the selection", "↑ ↓ ← →".to_string()),
        ("Extend the selection", format!("{shift} + arrows")),
        ("First / last item", "Home / End".to_string()),
        ("Page up / down", "PgUp / PgDn".to_string()),
        ("Show / hide the preview", in_prose("space")),
        ("System Quick Look", in_prose("shift-space")),
        (enter, in_prose("enter")),
        ("Enclosing folder", in_prose("backspace")),
        ("Move to Trash", in_prose("delete")),
        ("Clear the selection", in_prose("escape")),
        ("Filter this folder", "type any letter".to_string()),
        (
            "Palette actions for a result",
            format!("{} in the palette", in_prose("secondary-k")),
        ),
    ];
    let quick_look = crate::platform::CAPABILITIES.quick_look;
    out.extend(
        fixed
            .into_iter()
            .filter(|(label, _)| quick_look || *label != "System Quick Look")
            .map(|(label, keys)| Line {
                label: label.to_string(),
                keys,
            }),
    );
    out.sort_by_key(|l| l.label.to_lowercase());
    out
}

/// Lines whose label or keys contain `query` (case-insensitive).
pub fn filter(lines: &[Line], query: &str) -> Vec<Line> {
    let query = query.trim().to_lowercase();
    lines
        .iter()
        .filter(|l| {
            query.is_empty()
                || l.label.to_lowercase().contains(&query)
                || l.keys.to_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

pub struct ShortcutReference {
    input: Entity<TextInput>,
    _subscription: Subscription,
}

impl EventEmitter<DismissEvent> for ShortcutReference {}

impl Focusable for ShortcutReference {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl ShortcutReference {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).with_placeholder("Type to filter…"));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |_, _, event: &TextInputEvent, _, cx| match event {
                TextInputEvent::Cancel => cx.emit(DismissEvent),
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Submit => {}
            },
        );
        ShortcutReference {
            input,
            _subscription: subscription,
        }
    }

    /// F1 (or whatever "Keyboard shortcuts" is bound to) closes it again.
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let pressed = super::capture::canonical(&event.keystroke);
        let closes = pressed.as_deref() == Some("f1")
            || pressed.is_some_and(|p| {
                let global = cx.global::<KeymapGlobal>();
                global
                    .registry
                    .iter()
                    .find(|a| a.id == "help.shortcuts")
                    .is_some_and(|a| keymap::effective(a, &global.file).contains(&p))
            });
        if closes {
            cx.stop_propagation();
            cx.emit(DismissEvent);
        }
    }
}

impl Render for ShortcutReference {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let all = {
            let global = cx.global::<KeymapGlobal>();
            let return_opens = crate::keymap::return_opens_items(cx);
            lines(&global.registry, &global.file, return_opens)
        };
        let shown = filter(&all, self.input.read(cx).text());
        let hover = theme.hover;
        let rows = shown.into_iter().enumerate().map(|(i, line)| {
            div()
                .id(("shortcut-line", i))
                .h(px(26.))
                .px(px(10.))
                .flex()
                .flex_row()
                .items_center()
                .rounded(px(5.))
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(theme.text)
                        .child(SharedString::from(line.label)),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme.hover)
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(line.keys)),
                )
        });
        div()
            .id("shortcut-reference")
            .key_context("ShortcutReference")
            .on_key_down(cx.listener(Self::on_key_down))
            .w(px(520.))
            .h(px(560.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(12.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child("Keyboard Shortcuts"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.text_dim)
                            .child("Rebind in Settings · F1 / Esc to close"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.accent)
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .id("shortcut-lines")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
    }
}

/// The Help menu: "Keyboard Shortcuts" (spec 35 §10, optional addition).
pub fn help_menu() -> gpui::Menu {
    gpui::Menu {
        name: "Help".into(),
        items: vec![gpui::MenuItem::action(
            "Keyboard Shortcuts",
            help::ShowShortcuts,
        )],
    }
}

/// Handle `ShowShortcuts` in the main window (one line in
/// `workspace/actions.rs`).
pub fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element.on_action(cx.listener(|ws, _: &help::ShowShortcuts, window, cx| {
        let reference = cx.new(|cx| ShortcutReference::new(window, cx));
        ws.show_overlay(reference, Placement::Modal, window, cx);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_bound_actions_and_fixed_keys_sorted() {
        let registry = crate::actions::registry();
        let file = KeymapFile::default();
        let all = lines(&registry, &file, false);
        assert!(all
            .iter()
            .any(|l| l.label == "New tab" && l.keys == keystroke::display("secondary-t")));
        assert!(all
            .iter()
            .any(|l| l.label == "Rename" && l.keys == in_prose("enter")));
        assert!(all
            .iter()
            .any(|l| l.label == "Keyboard shortcuts" && l.keys == "F1"));
        // Unbound actions are not listed.
        assert!(!all.iter().any(|l| l.label == "Sort by Name"));
        let labels: Vec<String> = all.iter().map(|l| l.label.to_lowercase()).collect();
        let mut sorted = labels.clone();
        sorted.sort();
        assert_eq!(labels, sorted);

        let opens = lines(&registry, &file, true);
        assert!(opens
            .iter()
            .any(|l| l.label == "Open the selection" && l.keys == in_prose("enter")));
    }

    #[test]
    fn filtering_by_label_or_key() {
        let all = lines(&crate::actions::registry(), &KeymapFile::default(), false);
        let tabs = filter(&all, "TAB");
        assert!(tabs.iter().any(|l| l.label == "New tab"));
        assert!(tabs.iter().all(|l| {
            l.label.to_lowercase().contains("tab") || l.keys.to_lowercase().contains("tab")
        }));
        let by_key = filter(&all, &keystroke::display("secondary-t"));
        assert!(by_key.iter().any(|l| l.label == "New tab"));
        assert_eq!(filter(&all, "").len(), all.len());
    }
}
