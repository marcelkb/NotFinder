//! Settings › Customization (docs/specs/33-themes.md, 34-settings.md §6):
//! Theme (presets, "Match macOS appearance"), Colors, Menu, App Icon and
//! Icon Pack, then "Reset Customization to Default".
//!
//! Files: `themes.rs` (Theme), `colors.rs` (Colors and the hex fields'
//! editing), `menu.rs` (Menu), `icons.rs` (App Icon and Icon Pack).

mod colors;
mod icons;
mod menu;
pub(crate) mod themes;

use gpui::{div, prelude::*, AnyElement, Context, Window};

use super::capture::HexTarget;
use super::widgets;
use super::SettingsView;
use crate::theme::ActiveTheme;

pub use colors::on_hex_key;

const SECTIONS: &[&str] = &["Theme", "Colors", "Menu", "App Icon", "Icon Pack"];
/// Without App Icon, where the platform can't change the app's icon.
const SECTIONS_WITHOUT_APP_ICON: &[&str] = &["Theme", "Colors", "Menu", "Icon Pack"];

/// The page's sections, in the order [`render`] draws their cards.
pub fn sections() -> &'static [&'static str] {
    if crate::platform::CAPABILITIES.app_icon {
        SECTIONS
    } else {
        SECTIONS_WITHOUT_APP_ICON
    }
}

pub fn render(
    view: &mut SettingsView,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<AnyElement> {
    let theme = cx.theme().clone();
    let app_icon = crate::platform::CAPABILITIES
        .app_icon
        .then(|| icons::render_app_icon(view, window, cx));
    let mut blocks = vec![
        widgets::page_header(
            "Customization",
            "Make NotFinder yours: palette, menus, app icon.",
            &theme,
        )
        .into_any_element(),
        themes::render(view, cx),
        colors::render(view, cx),
        menu::render(view, cx),
    ];
    blocks.extend(app_icon);
    blocks.extend([
        icons::render_icon_pack(view, cx),
        div()
            .flex()
            .child(
                widgets::destructive_button(
                    "settings-reset-customization",
                    "Reset Customization to Default",
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.capture = None;
                    crate::theme::reset_customization(cx);
                    icons::icon_pack_changed(cx);
                })),
            )
            .into_any_element(),
    ]);
    blocks
}

/// The hex field for `target`, showing the typed digits while it is being
/// edited; clicking it starts editing.
fn hex_field_for(
    view: &SettingsView,
    target: HexTarget,
    id: &'static str,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let value = colors::current(target, crate::theme::customization(cx));
    let editing = match &view.capture {
        Some(super::capture::Capture::Hex {
            target: t,
            typed,
            error,
        }) if *t == target => Some((typed.as_str(), *error)),
        _ => None,
    };
    widgets::hex_field(id, value, editing, &theme)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.start_capture(
                super::capture::Capture::Hex {
                    target,
                    typed: String::new(),
                    error: false,
                },
                window,
                cx,
            );
        }))
        .into_any_element()
}
