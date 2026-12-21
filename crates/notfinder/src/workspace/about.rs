//! About NotFinder (docs/specs/40-extended-features.md F26): the standard
//! macOS About panel with "Version x.y.z (build)". The build id comes from
//! the same helper Settings › Software Update uses.

use gpui::App;

use crate::updater::version;

/// Show AppKit's About panel.
pub fn show(cx: &mut App) {
    if let Err(e) = crate::platform::about::show_about_panel(
        "NotFinder",
        version::CURRENT,
        &version::build_id(),
    ) {
        log::warn!("can't show the About panel: {e:#}");
    }
    cx.activate(true);
}
