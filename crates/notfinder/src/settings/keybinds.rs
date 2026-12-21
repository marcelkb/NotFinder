//! Settings › Keybinds (docs/specs/35-keybindings.md §1–8): the preset
//! switch, a conflict banner, every rebindable action by category with its
//! binding chip, recording, and "Reset Shortcuts to Default".

use std::collections::BTreeMap;

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Keystroke, SharedString, Window};

use super::capture::{self, Capture, RecordOutcome};
use super::widgets::{self, card};
use super::SettingsView;
use crate::keymap::conflicts::ConflictWith;
use crate::keymap::{self, keystroke, Category, KeyAction, KeymapGlobal, Preset};
use crate::theme::ActiveTheme;

const CATEGORIES: [Category; 9] = [
    Category::PaletteAndSearch,
    Category::TabsAndPanes,
    Category::Navigation,
    Category::SelectionAndClipboard,
    Category::FileOperations,
    Category::View,
    Category::Preview,
    Category::Help,
    Category::PaletteEditing,
];

/// A key press while recording a shortcut for `id`.
pub fn on_record_key(
    view: &mut SettingsView,
    id: &'static str,
    keystroke: &Keystroke,
    cx: &mut Context<SettingsView>,
) {
    match capture::record_outcome(keystroke) {
        RecordOutcome::Ignore => return,
        RecordOutcome::Cancel => {}
        RecordOutcome::Clear => keymap::set_override(id, None, cx),
        RecordOutcome::Record(key) => keymap::set_override(id, Some(key), cx),
    }
    view.capture = None;
    cx.notify();
}

/// "Also used by Copy files, built-in ↩ (rename / open) — only one will run".
fn conflict_note(conflicts: &[ConflictWith]) -> String {
    let mut names: Vec<String> = Vec::new();
    for c in conflicts {
        let name = match c {
            ConflictWith::Action { label, .. } => label.to_string(),
            ConflictWith::Fixed { description, .. } => format!("built-in {description}"),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    format!("Also used by {} — only one will run", names.join(", "))
}

fn preset_switch(current: Preset, cx: &mut Context<SettingsView>) -> AnyElement {
    let theme = cx.theme().clone();
    let segments = Preset::ALL.map(|preset| {
        let active = preset == current;
        let hover = theme.hover;
        div()
            .id(SharedString::from(format!(
                "keymap-preset-{}",
                preset.label()
            )))
            .px(px(12.))
            .py(px(4.))
            .rounded(px(5.))
            .text_size(px(12.))
            .cursor_pointer()
            .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
            .when(!active, |d| {
                d.text_color(theme.text).hover(move |s| s.bg(hover))
            })
            .child(preset.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.capture = None;
                keymap::set_preset(preset, cx);
            }))
    });
    widgets::row(
        "Preset",
        "Start from macOS or Windows Explorer shortcuts; your own changes are kept on top.",
        div()
            .flex()
            .flex_row()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .children(segments),
        &theme,
    )
    .into_any_element()
}

fn action_row(
    action: &KeyAction,
    keys: &[String],
    conflicts: Option<&Vec<ConflictWith>>,
    recording: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let conflicts = conflicts.filter(|_| !recording);
    let id = action.id;
    let (chip_text, chip_color): (SharedString, _) = if recording {
        (
            format!(
                "Press keys… ({} clear, esc cancel)",
                crate::keymap::keystroke::in_prose("backspace")
            )
            .into(),
            theme.text,
        )
    } else if keys.is_empty() {
        ("Unbound".into(), theme.text_dim)
    } else {
        (
            keys.iter()
                .map(|k| keystroke::display(k))
                .collect::<Vec<_>>()
                .join("  /  ")
                .into(),
            theme.text,
        )
    };
    let border = if recording {
        theme.accent
    } else if conflicts.is_some() {
        theme.error
    } else {
        theme.border_strong
    };
    let hover_border = theme.accent;
    let chip = div()
        .id(SharedString::from(format!("keymap-chip-{id}")))
        .min_w(px(150.))
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .bg(theme.surface)
        .border_1()
        .border_color(border)
        .text_size(px(12.))
        .text_color(chip_color)
        .text_center()
        .cursor_pointer()
        .hover(move |s| s.border_color(hover_border))
        .child(chip_text)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.start_capture(Capture::Record { id }, window, cx);
        }));
    div()
        .px(px(16.))
        .py(px(8.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(div().text_color(theme.text).child(action.label))
                .children(action.also_hint().map(|hint| {
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_dim)
                        .child(hint)
                }))
                .children(conflicts.map(|c| {
                    div()
                        .text_size(px(11.))
                        .text_color(theme.error)
                        .child(conflict_note(c))
                })),
        )
        .child(chip)
        .into_any_element()
}

pub fn render(
    view: &mut SettingsView,
    _window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<AnyElement> {
    let theme = cx.theme().clone();
    let recording = match &view.capture {
        Some(Capture::Record { id }) => Some(*id),
        _ => None,
    };
    let (registry, file) = {
        let global = cx.global::<KeymapGlobal>();
        (global.registry.clone(), global.file.clone())
    };
    let conflicts: BTreeMap<String, Vec<ConflictWith>> = keymap::current_conflicts(cx);
    let conflicting = conflicts
        .keys()
        .filter(|id| Some(id.as_str()) != recording)
        .count();

    let mut blocks = vec![
        widgets::page_header(
            "Keybinds",
            format!(
                "Click a shortcut, then press the keys. {} clears it, Esc cancels.",
                crate::keymap::keystroke::in_prose("backspace")
            ),
            &theme,
        )
        .into_any_element(),
        div()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface.opacity(0.2))
            .child(preset_switch(file.preset, cx))
            .into_any_element(),
    ];
    if conflicting > 0 {
        let noun = if conflicting == 1 {
            "shortcut conflicts"
        } else {
            "shortcuts conflict"
        };
        blocks.push(
            div()
                .px(px(14.))
                .py(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.error)
                .bg(theme.error.opacity(0.08))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.error)
                        .child(format!("{conflicting} {noun}")),
                )
                .child(div().text_size(px(12.)).text_color(theme.text_muted).child(
                    "Rebind or clear one shortcut of each pair; otherwise only one of them runs.",
                ))
                .into_any_element(),
        );
    }
    for category in CATEGORIES {
        let actions: Vec<&KeyAction> = registry.iter().filter(|a| a.category == category).collect();
        if actions.is_empty() {
            continue;
        }
        let rows = actions
            .into_iter()
            .map(|action| {
                let keys = keymap::effective(action, &file);
                action_row(
                    action,
                    &keys,
                    conflicts.get(action.id),
                    recording == Some(action.id),
                    cx,
                )
            })
            .collect();
        blocks.push(card(category.label(), None, rows, &theme).into_any_element());
    }
    blocks.push(
        div()
            .flex()
            .child(
                widgets::destructive_button(
                    "settings-reset-keys",
                    "Reset Shortcuts to Default",
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.capture = None;
                    keymap::reset_overrides(cx);
                })),
            )
            .into_any_element(),
    );
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_notes() {
        let note = conflict_note(&[
            ConflictWith::Action {
                id: "clip.copy_files".into(),
                label: "Copy files".into(),
                keystroke: "enter".into(),
            },
            ConflictWith::Fixed {
                keystroke: "enter".into(),
                description: "↩ (rename / open)".into(),
            },
        ]);
        assert_eq!(
            note,
            "Also used by Copy files, built-in ↩ (rename / open) — only one will run"
        );
    }
}
