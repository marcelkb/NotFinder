//! View: view modes, hidden files, sidebar, sorting (spec 35 §2, spec 12).

use gpui::actions;

use crate::keymap::{Category, KeyAction};

actions!(
    view,
    [
        ViewAsList,
        ViewAsIcons,
        ViewAsColumns,
        ViewAsGallery,
        /// Show / hide hidden files in every pane.
        ToggleHiddenFiles,
        /// Toggle the sidebar between full width and the icon rail.
        ToggleSidebar,
        SortByNone,
        SortByName,
        SortByKind,
        SortByDateModified,
        SortByDateCreated,
        SortBySize,
        /// Recents only (spec 40 F27): not in the menu bar's Sort By.
        SortByDateLastOpened,
        /// Keep folders above files for every sort key.
        ToggleFoldersFirst,
    ]
);

pub fn key_actions() -> Vec<KeyAction> {
    use Category::View as C;
    vec![
        KeyAction::new::<ViewAsList>("view.list", "View as List", C)
            .mac(&["secondary-1"])
            .windows(&["ctrl-shift-1"]),
        KeyAction::new::<ViewAsIcons>("view.icons", "View as Icons", C)
            .mac(&["secondary-2"])
            .windows(&["ctrl-shift-2"]),
        KeyAction::new::<ViewAsColumns>("view.columns", "View as Columns", C)
            .mac(&["secondary-3"])
            .windows(&["ctrl-shift-3"]),
        KeyAction::new::<ViewAsGallery>("view.gallery", "View as Gallery", C)
            .mac(&["secondary-4"])
            .windows(&["ctrl-shift-4"]),
        KeyAction::new::<ToggleHiddenFiles>("view.hidden", "Show / hide hidden files", C)
            .mac(&["secondary->"]),
        KeyAction::new::<ToggleSidebar>("view.sidebar", "Hide / show sidebar", C),
        KeyAction::new::<SortByNone>("view.sort_none", "Sort by None", C),
        KeyAction::new::<SortByName>("view.sort_name", "Sort by Name", C),
        KeyAction::new::<SortByKind>("view.sort_kind", "Sort by Kind", C),
        KeyAction::new::<SortByDateModified>("view.sort_modified", "Sort by Date Modified", C),
        KeyAction::new::<SortByDateCreated>("view.sort_created", "Sort by Date Created", C),
        KeyAction::new::<SortBySize>("view.sort_size", "Sort by Size", C),
        KeyAction::new::<SortByDateLastOpened>(
            "view.sort_last_opened",
            "Sort by Date Last Opened (Recents)",
            C,
        ),
        KeyAction::new::<ToggleFoldersFirst>("view.folders_first", "Keep folders on top", C),
    ]
}
