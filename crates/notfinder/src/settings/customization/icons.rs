//! Customization › App Icon (docs/specs/33-themes.md §5) and Icon Pack
//! (§6).

use std::path::PathBuf;

use gpui::{div, img, prelude::*, px, AnyElement, App, Context, Window};
use nf_core::places::StandardPlace;
use nf_theme::{AppIcon, AppIconMode};

use super::super::widgets::{self, card};
use super::super::SettingsView;
use crate::dialogs::folder_picker::{self, FolderPicker, Pick};
use crate::theme::{self as app_theme, ActiveTheme};

/// The background images the App Icon accepts.
const BACKGROUND_TYPES: &[&str] = &["png", "jpg", "jpeg"];

/// Ask for a background image with NotFinder's picker (from Pictures, or
/// home without it), copy it into the support folder and use it.
fn choose_background(window: &mut Window, cx: &mut App) {
    let start = StandardPlace::Pictures
        .path()
        .filter(|pictures| pictures.is_dir())
        .unwrap_or_else(nf_core::places::home_dir);
    let picker = cx.new(|cx| {
        FolderPicker::new(
            "Choose Background Image",
            Pick::File(BACKGROUND_TYPES),
            start,
            |source, _, cx| use_background(source, cx),
            cx,
        )
    });
    folder_picker::show(picker, window, cx);
}

fn use_background(source: PathBuf, cx: &mut App) {
    cx.spawn(async move |cx| {
        let Ok(stored) = cx
            .background_executor()
            .spawn(async move {
                image::open(&source)?;
                app_theme::store_icon_image(&source)
            })
            .await
            .map_err(|e| {
                cx.update(|cx| {
                    crate::notices::show_error(
                        cx,
                        format!("Couldn't use that image as the icon background: {e}"),
                    )
                })
                .ok();
            })
        else {
            return;
        };
        cx.update(|cx| app_theme::update(cx, |c| c.app_icon = AppIcon::image(stored)))
            .ok();
    })
    .detach();
}

pub fn render_app_icon(
    _view: &mut SettingsView,
    _window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let setting = app_theme::customization(cx).app_icon.clone();
    let current = (setting.mode == AppIconMode::Color)
        .then_some(setting.color)
        .flatten();
    let header = div()
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(16.))
        .child(
            img(app_theme::dock_icon_preview(cx))
                .size(px(80.))
                .flex_none(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(widgets::note(
                    "Pick a colour below or upload an image for the icon's background. PNG \
                     or JPG; square looks best.",
                    &theme,
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.))
                        .child(
                            widgets::button("app-icon-upload", "Upload Background…", &theme)
                                .on_click(|_, window, cx| choose_background(window, cx)),
                        )
                        .child(
                            widgets::destructive_button("app-icon-reset", "Reset", &theme)
                                .on_click(|_, _, cx| {
                                    app_theme::update(cx, |c| c.app_icon = AppIcon::default())
                                }),
                        ),
                ),
        )
        .into_any_element();
    let swatches = div()
        .px(px(16.))
        .py(px(12.))
        .child(widgets::swatch_grid(
            "app-icon-swatch",
            current,
            &theme,
            |color, cx| app_theme::update(cx, |c| c.app_icon = AppIcon::color(color)),
        ))
        .into_any_element();
    card(
        "App Icon",
        Some("The Dock icon.".into()),
        vec![header, swatches],
        &theme,
    )
    .into_any_element()
}

/// After the pack changes: rebuild every icon.
pub fn icon_pack_changed(cx: &mut App) {
    crate::icons::clear_cache(cx);
}

/// Ask for the icon pack folder with NotFinder's picker, opened at the
/// current pack (home when there is none).
fn choose_pack(window: &mut Window, cx: &mut App) {
    let start = app_theme::icon_pack::current(cx)
        .filter(|path| path.is_dir())
        .unwrap_or_else(nf_core::places::home_dir);
    let picker = cx.new(|cx| {
        FolderPicker::new(
            "Choose Icon Pack",
            Pick::Folder,
            start,
            |folder, _, cx| {
                app_theme::update(cx, |c| c.icon_pack = Some(folder));
                icon_pack_changed(cx);
            },
            cx,
        )
    });
    folder_picker::show(picker, window, cx);
}

/// What the file list shows without a pack: the system's icons on macOS,
/// NotFinder's own elsewhere (there is no system icon lookup there yet).
const SYSTEM_ICONS: &str = if cfg!(target_os = "macos") {
    "macOS icons"
} else {
    "built-in icons"
};
const SYSTEM_ICON: &str = if cfg!(target_os = "macos") {
    "macOS icon"
} else {
    "built-in icon"
};

pub fn render_icon_pack(_view: &mut SettingsView, cx: &mut Context<SettingsView>) -> AnyElement {
    let theme = cx.theme().clone();
    let status = match app_theme::icon_pack::current(cx) {
        Some(path) => format!(
            "Current pack: {}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        ),
        None => format!("Using {SYSTEM_ICONS}"),
    };
    let body = div()
        .px(px(16.))
        .py(px(12.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().text_color(theme.text).child(status))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .child(
                    widgets::button("icon-pack-choose", "Choose Folder…", &theme)
                        .on_click(|_, window, cx| choose_pack(window, cx)),
                )
                .child(
                    widgets::button("icon-pack-clear", format!("Use {SYSTEM_ICONS}"), &theme)
                        .on_click(|_, _, cx| {
                            app_theme::update(cx, |c| c.icon_pack = None);
                            icon_pack_changed(cx);
                        }),
                ),
        )
        .child(widgets::note(
            format!(
                "Name the images folder.png, file.png, <extension>.png (pdf.png, rs.png) and \
             applications, desktop, documents, downloads, pictures, music, movies, home or \
             computer for the sidebar. PNG, JPG, GIF, TIFF, BMP or WebP; square PNGs with \
             transparency work best. Missing images keep the {SYSTEM_ICON}."
            ),
            &theme,
        ))
        .into_any_element();
    card(
        "Icon Pack",
        Some(format!("Replace the {SYSTEM_ICONS} with your own image set.").into()),
        vec![body],
        &theme,
    )
    .into_any_element()
}
