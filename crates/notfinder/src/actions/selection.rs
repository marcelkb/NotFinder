//! Selection (spec 35 §2 and the fixed list keys of §4).

use gpui::actions;

use crate::keymap::{Category, KeyAction};

actions!(
    sel,
    [
        /// Select every displayed item.
        SelectAll,
    ]
);

// Fixed keys of the file list (bound in `keymap/fixed.rs`, not rebindable).
actions!(
    listing,
    [
        SelectNext,
        SelectPrevious,
        ExtendNext,
        ExtendPrevious,
        SelectFirst,
        SelectLast,
        ExtendFirst,
        ExtendLast,
        PageUp,
        PageDown,
        ExtendPageUp,
        ExtendPageDown,
        /// Esc: clear the selection (the focused item stays).
        ClearSelection,
    ]
);

pub fn key_actions() -> Vec<KeyAction> {
    use Category::SelectionAndClipboard as C;
    vec![KeyAction::new::<SelectAll>("sel.all", "Select all", C).mac(&["secondary-a"])]
}
