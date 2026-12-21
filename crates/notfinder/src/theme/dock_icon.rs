//! The Dock icon background (docs/specs/33-themes.md §5): compose the icon
//! off the main thread from the bundled artwork and set it as the running
//! app's icon. The pixel rules live in `nf_theme::app_icon`.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{App, Global};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};
use nf_theme::{AppIcon, AppIconMode};

/// The squircle artwork (the logo fills the canvas).
const BASE_ART: &[u8] = include_bytes!("../../../../assets/logo.png");
/// Output size, and the squircle's size on it (Apple's 824/1024 grid).
const CANVAS: u32 = 512;
const BODY: u32 = CANVAS * 824 / 1024;

/// The composed icon, for the preview in Settings.
#[derive(Default)]
struct Preview(Option<Arc<gpui::Image>>);

impl Global for Preview {}

/// The icon as it looks with the current setting (the artwork itself until
/// a composed icon is ready).
pub fn preview(cx: &App) -> Arc<gpui::Image> {
    cx.try_global::<Preview>()
        .and_then(|p| p.0.clone())
        .unwrap_or_else(|| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                BASE_ART.to_vec(),
            ))
        })
}

/// Set the Dock icon for the current setting: Default restores the bundle
/// icon; Colour and Image are composed in the background, then applied.
pub fn apply_dock_icon(cx: &mut App) {
    let setting = super::customization(cx).app_icon.clone();
    if setting.mode == AppIconMode::Default {
        cx.set_global(Preview(None));
        if let Err(e) = crate::platform::dock_icon::reset_app_icon() {
            log::warn!("can't reset the Dock icon: {e}");
        }
        return;
    }
    let compose = cx.background_executor().spawn({
        let setting = setting.clone();
        async move { compose(&setting) }
    });
    cx.spawn(async move |cx| {
        let result = compose.await;
        cx.update(|cx| {
            // Only apply if the setting didn't change meanwhile.
            if super::customization(cx).app_icon != setting {
                return;
            }
            match result {
                Ok(png) => {
                    if let Err(e) = crate::platform::dock_icon::set_app_icon(&png) {
                        log::warn!("can't set the Dock icon: {e}");
                    }
                    cx.set_global(Preview(Some(Arc::new(gpui::Image::from_bytes(
                        gpui::ImageFormat::Png,
                        png,
                    )))));
                    cx.refresh_windows();
                }
                Err(e) => {
                    log::warn!("can't compose the Dock icon: {e:#}; using the default");
                    // A stored image that is gone falls back to Default.
                    if setting.mode == AppIconMode::Image {
                        super::update(cx, |c| c.app_icon = AppIcon::default());
                    }
                }
            }
        })
        .ok();
    })
    .detach();
}

/// The composed icon as PNG bytes. Blocks.
fn compose(setting: &AppIcon) -> Result<Vec<u8>> {
    let mut art = image::load_from_memory_with_format(BASE_ART, ImageFormat::Png)
        .context("bundled artwork")?
        .to_rgba8();
    match setting.mode {
        AppIconMode::Default => {}
        AppIconMode::Color => {
            let color = setting.color.context("no colour")?;
            nf_theme::app_icon::recolor(&mut art, color);
        }
        AppIconMode::Image => {
            let path = setting.image.as_deref().context("no image")?;
            let user = image::open(path)
                .with_context(|| format!("can't open {}", path.display()))?
                .resize_to_fill(art.width(), art.height(), FilterType::Lanczos3)
                .to_rgba8();
            nf_theme::app_icon::fill_with_image(&mut art, &user);
        }
    }
    // Place the squircle on a canvas with Apple's margins, so the icon is
    // the same size as other apps' in the Dock.
    let body = image::imageops::resize(&art, BODY, BODY, FilterType::Lanczos3);
    let mut canvas = RgbaImage::new(CANVAS, CANVAS);
    let offset = ((CANVAS - BODY) / 2) as i64;
    image::imageops::overlay(&mut canvas, &body, offset, offset);
    let mut png = Vec::new();
    DynamicImage::ImageRgba8(canvas).write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
    Ok(png)
}

/// Copy a chosen background image into the support folder (keeping its
/// extension) so it survives the original being moved. Blocks.
pub fn store_icon_image(source: &Path) -> Result<PathBuf> {
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "png".to_string());
    let dir = crate::paths::support_dir();
    std::fs::create_dir_all(&dir)?;
    // A new name each time, so the composed icon never reads a stale copy.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let target = dir.join(format!("app-icon-background-{stamp}.{ext}"));
    std::fs::copy(source, &target).with_context(|| format!("can't copy {}", source.display()))?;
    // Remove older copies.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("app-icon-background-") && path != target {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_every_mode() {
        let colour = compose(&AppIcon::color(nf_theme::Rgba::hex(0x20a040))).unwrap();
        let decoded = image::load_from_memory(&colour).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (CANVAS, CANVAS));
        // The margin is transparent; the middle of the squircle is opaque.
        assert_eq!(decoded.get_pixel(2, 2).0[3], 0);
        assert!(decoded.get_pixel(CANVAS / 2, CANVAS - 60).0[3] > 200);

        let missing = AppIcon::image(PathBuf::from("/nonexistent/background.png"));
        assert!(compose(&missing).is_err());
    }
}
