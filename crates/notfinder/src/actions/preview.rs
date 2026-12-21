//! Preview, inspector, Quick Look and Get Info (spec 35 §2 "Preview",
//! `file.info`; spec 32 §5). Handlers: `preview/actions.rs`.

use gpui::actions;

use crate::keymap::{Category, KeyAction};

actions!(
    preview,
    [
        /// Space: show / hide the preview (flips the Preview setting).
        TogglePreview,
        /// Show / hide the Information section of the inspector.
        ToggleInformation,
        /// The system Quick Look panel for the selection.
        QuickLook,
        /// Scroll the preview up by 120 px without moving the list focus.
        ScrollPreviewUp,
        /// Scroll the preview down by 120 px without moving the list focus.
        ScrollPreviewDown,
        /// PDF zoom in.
        ZoomPreviewIn,
        /// PDF zoom out.
        ZoomPreviewOut,
        /// PDF zoom to fit the width (100 %).
        ZoomPreviewFit,
        /// The Get Info card for the selection's first item.
        GetInfo,
    ]
);

pub fn key_actions() -> Vec<KeyAction> {
    use Category::Preview as C;
    vec![
        KeyAction::new::<GetInfo>("file.info", "Get Info", Category::FileOperations)
            .mac(&["secondary-i"])
            .windows(&["alt-enter", "secondary-i"]),
        KeyAction::new::<QuickLook>("preview.quicklook", "Quick Look", C)
            .only_if(|| crate::platform::CAPABILITIES.quick_look)
            .mac(&["secondary-y"])
            .also("shift-space"),
        // ⌥↑ is "Enclosing folder" in the Windows Explorer preset.
        KeyAction::new::<ScrollPreviewUp>("preview.scroll_up", "Scroll preview up", C)
            .mac(&["alt-up"])
            .windows(&[]),
        KeyAction::new::<ScrollPreviewDown>("preview.scroll_down", "Scroll preview down", C)
            .mac(&["alt-down"])
            .windows(&[]),
        KeyAction::new::<ZoomPreviewIn>("preview.zoom_in", "Zoom preview in", C)
            .mac(&["secondary-="]),
        KeyAction::new::<ZoomPreviewOut>("preview.zoom_out", "Zoom preview out", C)
            .mac(&["secondary--"]),
        KeyAction::new::<ZoomPreviewFit>("preview.zoom_fit", "Zoom preview to fit", C)
            .mac(&["secondary-0"]),
    ]
}
