//! Palette & search (spec 35 §2 "Palette & search", "Palette text
//! editing"; spec 30, 31, 40 F14/F17/F22). Handlers: `search/mod.rs`
//! (workspace commands) and `palette/` (keys inside the palette).

use std::path::PathBuf;

use gpui::{actions, Action};

use crate::keymap::{Category, KeyAction};

actions!(
    palette,
    [
        /// Open or close the command palette (⌘P).
        TogglePalette,
        /// Search: opens or closes the palette (⌘F, spec 40 F17).
        Search,
        /// Palette editing: caret to the start of the query.
        CursorStart,
        /// Palette editing: caret to the end of the query.
        CursorEnd,
        /// Palette editing: select the whole query.
        SelectAllQuery,
        /// Palette editing: delete everything before the caret.
        DeleteToStart,
        /// Palette editing: recall an older query (history on).
        HistoryPrevious,
        /// Palette editing: recall a newer query (history on).
        HistoryNext,
        /// Fixed palette key ↑: previous result.
        SelectPreviousResult,
        /// Fixed palette key ↓: next result.
        SelectNextResult,
        /// Fixed palette key ⌘K: the actions panel of the selected result.
        ToggleActions,
        /// Fixed palette key ⌘↩: show a file in its folder (spec 40 F18).
        ShowInFolder,
        /// Fixed palette key ⇧↩: all hits in a results tab (spec 40 F19).
        AllResults,
    ]
);

actions!(
    find,
    [
        /// Find Files: a new tab searching the current folder by name,
        /// contained text, date and size (⌥⌘F, spec 40 F32).
        FindFiles,
    ]
);

actions!(
    filter,
    [
        /// Open the in-place filter of the active tab ("/").
        OpenFilter,
        /// Flat view: list the files of all subfolders (spec 40 F22).
        ToggleFlatView,
        /// Save the active tab's filter as a saved search, or forget it
        /// (spec 40 F14).
        ToggleSavedSearch,
    ]
);

/// Open the palette on one folder with its actions panel open (clicking
/// the current folder's crumb, spec 30 §2).
#[derive(Clone, Debug, Default, PartialEq, Action)]
#[action(namespace = palette, no_json)]
pub struct OpenPaletteForFolder {
    pub path: PathBuf,
}

pub fn key_actions() -> Vec<KeyAction> {
    use Category::PaletteAndSearch as C;
    use Category::PaletteEditing as E;
    vec![
        KeyAction::new::<TogglePalette>("palette.toggle", "Command palette", C)
            .mac(&["secondary-p"])
            .also_in("TerminalBar"),
        KeyAction::new::<Search>("palette.search", "Search (opens / closes the palette)", C)
            .mac(&["secondary-f"])
            .windows(&["secondary-f", "f3"])
            .also_in("TerminalBar"),
        KeyAction::new::<FindFiles>("find.files", "Find Files…", C).mac(&["secondary-alt-f"]),
        KeyAction::new::<OpenFilter>("filter.open", "Filter current folder", C).mac(&["/"]),
        KeyAction::new::<ToggleFlatView>("filter.flat", "Flat view on / off", C),
        KeyAction::new::<CursorStart>("palette.cursor_start", "Palette: cursor to start", E)
            .mac(&["secondary-left"]),
        KeyAction::new::<CursorEnd>("palette.cursor_end", "Palette: cursor to end", E)
            .mac(&["secondary-right"]),
        KeyAction::new::<SelectAllQuery>("palette.select_all", "Palette: select all", E)
            .mac(&["secondary-a"]),
        KeyAction::new::<DeleteToStart>("palette.delete_to_start", "Palette: delete to start", E)
            .mac(&["ctrl-u"]),
        KeyAction::new::<HistoryPrevious>("palette.history_prev", "Palette: previous history", E)
            .mac(&["up"]),
        KeyAction::new::<HistoryNext>("palette.history_next", "Palette: next history", E)
            .mac(&["down"]),
    ]
}
