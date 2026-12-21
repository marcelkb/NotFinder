//! Customization › Colors (docs/specs/33-themes.md §3): Background, Text
//! and Mouseover as hex field + swatch grid, and the hex fields' typing
//! rules (shared with the Menu section).

use gpui::{div, prelude::*, px, AnyElement, Context, Keystroke};
use nf_theme::{Customization, Rgba};

use super::super::capture::{self, Capture, HexKey, HexTarget, HEX_MAX};
use super::super::widgets::{self, card};
use super::super::SettingsView;
use crate::theme::{self as app_theme, ActiveTheme};

/// The colour a hex target currently has.
pub fn current(target: HexTarget, c: &Customization) -> Rgba {
    let p = &c.theme.palette;
    match target {
        HexTarget::Background => p.background,
        HexTarget::Text => p.text,
        HexTarget::Hover => p.hover,
        HexTarget::MenuBackground => c.menu.background,
        HexTarget::MenuText => c.menu.text,
    }
}

/// Set one colour. A palette edit changes only that role; the theme then
/// no longer equals a preset. A menu colour makes the menu custom.
pub fn apply(target: HexTarget, color: Rgba, c: &mut Customization) {
    let color = color.opaque();
    let mut theme = c.theme.clone();
    let p = &mut theme.palette;
    match target {
        HexTarget::Background => p.background = color,
        HexTarget::Text => p.text = color,
        HexTarget::Hover => p.hover = color,
        HexTarget::MenuBackground => return c.menu.set_background(color),
        HexTarget::MenuText => return c.menu.set_text(color),
    }
    if !theme.same_colors(&c.theme) {
        theme.name = "Custom".to_string();
        c.set_theme(theme);
    }
}

/// A key press in a hex field.
pub fn on_hex_key(
    view: &mut SettingsView,
    target: HexTarget,
    mut typed: String,
    keystroke: &Keystroke,
    cx: &mut Context<SettingsView>,
) {
    let mut error = false;
    match capture::hex_key(keystroke) {
        HexKey::Ignore => return,
        HexKey::Cancel => {
            view.capture = None;
            cx.notify();
            return;
        }
        HexKey::Digit(c) => {
            if typed.len() < HEX_MAX {
                typed.push(c);
            }
        }
        HexKey::Backspace => {
            typed.pop();
        }
        HexKey::Apply => match capture::parse_hex_input(&typed) {
            Some(color) => {
                view.capture = None;
                app_theme::update(cx, |c| apply(target, color, c));
                cx.notify();
                return;
            }
            None => error = true,
        },
    }
    view.capture = Some(Capture::Hex {
        target,
        typed,
        error,
    });
    cx.notify();
}

/// One colour block: title and description, the hex field, the swatches.
pub fn color_block(
    view: &SettingsView,
    target: HexTarget,
    id: &'static str,
    title: &'static str,
    description: &'static str,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let value = current(target, app_theme::customization(cx));
    let field = super::hex_field_for(view, target, id, cx);
    let view_handle = cx.weak_entity();
    let grid = widgets::swatch_grid(id, Some(value), &theme, move |color, cx| {
        app_theme::update(cx, |c| apply(target, color, c));
        // A swatch click ends typing in that colour's hex field.
        view_handle
            .update(cx, |view, cx| {
                if matches!(&view.capture, Some(Capture::Hex { target: t, .. }) if *t == target) {
                    view.cancel_capture(cx);
                }
            })
            .ok();
    });
    div()
        .px(px(16.))
        .py(px(12.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(widgets::row(title, description, field, &theme).p(px(0.)))
        .child(grid)
        .into_any_element()
}

pub fn render(view: &mut SettingsView, cx: &mut Context<SettingsView>) -> AnyElement {
    let theme = cx.theme().clone();
    let matching = app_theme::customization(cx).match_appearance.enabled;
    let mut rows = vec![
        color_block(
            view,
            HexTarget::Background,
            "color-background",
            "Background",
            "The main window and the file list.",
            cx,
        ),
        color_block(
            view,
            HexTarget::Text,
            "color-text",
            "Text",
            "Primary text.",
            cx,
        ),
        color_block(
            view,
            HexTarget::Hover,
            "color-hover",
            "Mouseover",
            "The highlight behind hovered rows and buttons.",
            cx,
        ),
    ];
    if matching {
        rows.insert(
            0,
            div()
                .px(px(16.))
                .py(px(10.))
                .child(widgets::note(
                    format!(
                        "{} is on: these edits are replaced the next time the appearance \
                         switches.",
                        super::themes::MATCH_APPEARANCE
                    ),
                    &theme,
                ))
                .into_any_element(),
        );
    }
    card(
        "Colors",
        Some("Core interface colors; each edit changes only that color.".into()),
        rows,
        &theme,
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nf_theme::presets;

    #[test]
    fn editing_one_role_changes_only_that_role() {
        let mut c = Customization::default();
        c.set_theme(presets::by_name("Nord").unwrap());
        let before = c.theme.palette;
        apply(HexTarget::Background, Rgba::hex(0x101010), &mut c);
        assert_eq!(c.theme.palette.background, Rgba::hex(0x101010));
        assert_eq!(c.theme.palette.sidebar, before.sidebar);
        assert_eq!(c.theme.palette.surface, before.surface);
        assert_eq!(c.theme.name, "Custom");
        assert_eq!(presets::matching(&c.theme), None);
    }

    #[test]
    fn menu_colours_become_custom() {
        let mut c = Customization::default();
        apply(HexTarget::MenuText, Rgba::hex(0xff0000), &mut c);
        assert!(c.menu.custom);
        assert_eq!(current(HexTarget::MenuText, &c), Rgba::hex(0xff0000));
        assert_eq!(c.theme, nf_theme::Theme::default());
    }
}
