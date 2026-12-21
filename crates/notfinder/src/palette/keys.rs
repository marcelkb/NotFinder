//! Keys inside the palette (spec 30 §9–11): result navigation, the ⌘K
//! panel, ⌘↩ / ⇧↩, palette editing actions, history, and the toggle key.
//!
//! Text editing itself is the `TextInput`'s. Its editing keys win over the
//! palette's (they are bound deeper), so the palette-editing actions act
//! when the user rebinds them to other keys.

use gpui::{
    App, Context, DismissEvent, Div, InteractiveElement, KeystrokeEvent, Stateful, Subscription,
    WeakEntity, Window,
};

use super::Palette;
use crate::actions::search::*;
use crate::keymap::{fixed::FixedKey, KeymapGlobal};
use crate::ui::TextInput;

/// The palette's fixed keys (registered by `keymap/fixed.rs`).
pub fn fixed_keys() -> Vec<FixedKey> {
    let key = |keystroke, action: Box<dyn gpui::Action>| FixedKey {
        keystroke,
        context: Some("Palette"),
        action,
    };
    vec![
        key("up", Box::new(SelectPreviousResult)),
        key("down", Box::new(SelectNextResult)),
        key("secondary-k", Box::new(ToggleActions)),
        key("secondary-enter", Box::new(ShowInFolder)),
        key("shift-enter", Box::new(AllResults)),
    ]
}

/// Keys that work on the ⌘K panel; any other key closes it first.
const PANEL_KEYS: &[&str] = &["up", "down", "enter", "escape", "secondary-k"];

/// Is `keystroke` bound to the palette toggle or Search? Those close the
/// palette even while its text field has the keyboard (spec 40 F17).
fn is_toggle_key(keystroke: &str, cx: &App) -> bool {
    let Some(global) = cx.try_global::<KeymapGlobal>() else {
        return false;
    };
    global
        .registry
        .iter()
        .filter(|a| a.id == "palette.toggle" || a.id == "palette.search")
        .any(|a| {
            crate::keymap::effective(a, &global.file)
                .iter()
                .any(|k| k == keystroke)
        })
}

/// Watch keystrokes while the palette is focused: the toggle key closes
/// it; any key other than the panel's own closes the ⌘K panel and is then
/// processed normally.
pub(super) fn intercept(palette: WeakEntity<Palette>, cx: &mut Context<Palette>) -> Subscription {
    cx.intercept_keystrokes(move |event: &KeystrokeEvent, _window, cx| {
        if !event.context_stack.iter().any(|c| c.contains("Palette")) {
            return;
        }
        let Some(palette) = palette.upgrade() else {
            return;
        };
        let keystroke =
            crate::keymap::keystroke::normalize(&event.keystroke.unparse()).unwrap_or_default();
        if is_toggle_key(&keystroke, cx) {
            cx.stop_propagation();
            palette.update(cx, |_, cx| cx.emit(DismissEvent));
            return;
        }
        let panel_key = PANEL_KEYS
            .iter()
            .any(|k| crate::keymap::keystroke::normalize(k).as_deref() == Some(keystroke.as_str()));
        if !panel_key {
            palette.update(cx, |p, cx| {
                if p.actions_open {
                    p.actions_open = false;
                    cx.notify();
                }
            });
        }
    })
}

impl Palette {
    pub(super) fn register_keys(
        &self,
        element: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        element
            .on_action(cx.listener(|this, _: &SelectPreviousResult, _, cx| this.up(cx)))
            .on_action(cx.listener(|this, _: &SelectNextResult, _, cx| this.down(cx)))
            .on_action(cx.listener(|this, _: &HistoryPrevious, _, cx| this.history_older(cx)))
            .on_action(cx.listener(|this, _: &HistoryNext, _, cx| this.history_newer(cx)))
            .on_action(cx.listener(|this, _: &ToggleActions, _, cx| this.toggle_actions(cx)))
            .on_action(
                cx.listener(|this, _: &ShowInFolder, window, cx| this.show_in_folder(window, cx)),
            )
            .on_action(cx.listener(|this, _: &AllResults, window, cx| this.all_results(window, cx)))
            .on_action(cx.listener(|this, _: &CursorStart, _, cx| {
                this.input.update(cx, |i, cx| i.select(0..0, cx))
            }))
            .on_action(cx.listener(|this, _: &CursorEnd, _, cx| {
                this.input.update(cx, |i, cx| {
                    let end = i.text().len();
                    i.select(end..end, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &SelectAllQuery, _, cx| {
                this.input.update(cx, |i, cx| {
                    let end = i.text().len();
                    i.select(0..end, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &DeleteToStart, window, cx| {
                this.input
                    .update(cx, |i, cx| delete_to_start(i, window, cx))
            }))
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.actions_open {
            self.action_ix = self.action_ix.saturating_sub(1);
            cx.notify();
        } else {
            self.move_selection(-1, cx);
        }
    }

    fn down(&mut self, cx: &mut Context<Self>) {
        if self.actions_open {
            let count = self.selected_row().map(|r| r.actions().len()).unwrap_or(0);
            self.action_ix = (self.action_ix + 1).min(count.saturating_sub(1));
            cx.notify();
        } else {
            self.move_selection(1, cx);
        }
    }

    /// ↑ with history on: recall an older query while the query is empty
    /// or still the recalled entry; otherwise move the selection.
    fn history_older(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        let recall = if !self.actions_open && super::history::enabled(cx) {
            super::history::with(cx, |h| {
                (text.is_empty() || h.recalled() == Some(text.as_str()))
                    .then(|| h.older().map(str::to_string))
                    .flatten()
            })
            .flatten()
        } else {
            None
        };
        match recall {
            Some(query) => self.recall(query, cx),
            None => self.up(cx),
        }
    }

    /// ↓ with history on: a newer query (empty past the newest) while the
    /// query is the recalled entry; otherwise move the selection.
    fn history_newer(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        let recall = if !self.actions_open && super::history::enabled(cx) {
            super::history::with(cx, |h| {
                (h.recalled() == Some(text.as_str()))
                    .then(|| h.newer().map(str::to_string))
                    .flatten()
            })
            .flatten()
        } else {
            None
        };
        match recall {
            Some(query) => self.recall(query, cx),
            None => self.down(cx),
        }
    }

    fn recall(&mut self, query: String, cx: &mut Context<Self>) {
        self.recalling = true;
        self.input.update(cx, |i, cx| i.set_text(query, cx));
    }

    fn toggle_actions(&mut self, cx: &mut Context<Self>) {
        if self.actions_open {
            self.actions_open = false;
        } else if self.selected_row().is_some_and(|r| !r.actions().is_empty()) {
            self.actions_open = true;
            self.action_ix = 0;
        }
        cx.notify();
    }
}

/// ⌃U: delete everything before the caret, keep the rest.
fn delete_to_start(input: &mut TextInput, window: &mut Window, cx: &mut Context<TextInput>) {
    use gpui::EntityInputHandler;
    let Some(selection) = input.selected_text_range(false, window, cx) else {
        return;
    };
    let caret_utf16 = if selection.reversed {
        selection.range.start
    } else {
        selection.range.end
    };
    if caret_utf16 == 0 {
        return;
    }
    input.replace_text_in_range(Some(0..caret_utf16), "", window, cx);
}
