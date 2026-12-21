//! Customization › Theme: "Match macOS appearance" (F24) and the grid of
//! preset cards (docs/specs/33-themes.md §2).

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString};
use nf_theme::{presets, Theme};

use super::super::widgets::{self, card, row, switch};
use super::super::SettingsView;

/// The switch's title, named after the system whose light and dark mode
/// it follows.
pub const MATCH_APPEARANCE: &str = if cfg!(target_os = "macos") {
    "Match macOS appearance"
} else {
    "Match Windows appearance"
};
/// The system named in the switch's description.
const SYSTEM: &str = if cfg!(target_os = "macos") {
    "macOS"
} else {
    "Windows"
};
use crate::theme::{self as app_theme, to_hsla, ActiveTheme};

fn preset_card(
    index: usize,
    preset: Theme,
    selected: bool,
    mode_label: Option<&'static str>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let p = preset.palette;
    let accent = theme.accent;
    let name = preset.name.clone();
    div()
        .id(("theme-preset", index))
        .w(px(150.))
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .rounded(px(8.))
        .bg(to_hsla(p.background))
        .border_2()
        .border_color(if selected { accent } else { theme.border })
        .cursor_pointer()
        .hover(move |s| s.border_color(accent))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .children(
                    [p.sidebar, p.surface, p.accent, p.text]
                        .map(|c| widgets::color_dot(c, 14., to_hsla(p.strong_border))),
                )
                .children(mode_label.map(|label| {
                    div()
                        .ml_auto()
                        .px(px(5.))
                        .rounded(px(4.))
                        .bg(to_hsla(p.accent))
                        .text_size(px(9.))
                        .text_color(gpui::white())
                        .child(label)
                })),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(to_hsla(p.text))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(SharedString::from(preset.name.clone())),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.capture = None;
            app_theme::choose_preset(&name, cx);
        }))
        .into_any_element()
}

pub fn render(_view: &mut SettingsView, cx: &mut Context<SettingsView>) -> AnyElement {
    let theme = cx.theme().clone();
    let custom = app_theme::customization(cx).clone();
    let matching = custom.match_appearance.clone();
    let description = format!(
        "Follow {SYSTEM} light and dark mode. Light mode: {} · Dark mode: {}. Clicking a \
         preset assigns it to the mode that fits its brightness.",
        matching.light, matching.dark
    );
    let match_row = row(
        MATCH_APPEARANCE,
        description,
        switch("settings-match-appearance", matching.enabled, &theme)
            .on_click(move |_, _, cx| app_theme::set_match_appearance(!matching.enabled, cx)),
        &theme,
    )
    .into_any_element();

    let current = custom.theme.clone();
    let cards: Vec<AnyElement> = presets::builtin()
        .into_iter()
        .enumerate()
        .map(|(i, preset)| {
            let selected = preset.same_colors(&current);
            let mode = if !custom.match_appearance.enabled {
                None
            } else if preset.name == custom.match_appearance.light {
                Some("Light mode")
            } else if preset.name == custom.match_appearance.dark {
                Some("Dark mode")
            } else {
                None
            };
            preset_card(i, preset, selected, mode, cx)
        })
        .collect();
    let grid = div()
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.))
        .children(cards)
        .into_any_element();
    card(
        "Theme",
        Some("Pick a starting palette, then fine-tune the colors below.".into()),
        vec![match_row, grid],
        &theme,
    )
    .into_any_element()
}
