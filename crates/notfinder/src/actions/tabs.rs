//! Tabs & panes (spec 35 §2, spec 11).

use std::path::PathBuf;

use gpui::{actions, Action, EntityId};

use crate::keymap::{Category, KeyAction};

actions!(
    tab,
    [
        /// New tab in the active pane, on the same folder.
        NewTab,
        /// Close the active tab (never the very last one).
        CloseTab,
        /// Next tab in the active pane, wrapping around.
        NextTab,
        /// Previous tab in the active pane, wrapping around.
        PreviousTab,
        /// Open the focused folder in a new tab.
        OpenFolderInNewTab,
        /// Open Recents in a new tab (the sidebar row's menu).
        OpenRecentsInNewTab,
        /// Open the Trash in a new tab (the sidebar row's menu).
        OpenTrashInNewTab,
        /// Open Disk Usage of the home folder in a new tab (the sidebar row's menu).
        OpenDiskUsageInNewTab,
    ]
);

actions!(
    pane,
    [
        /// Activate the other pane when the canvas is split.
        SwitchPane,
        /// Move the active tab into a right-hand pane (split the canvas).
        SplitRight,
    ]
);

/// A tab chosen in the tab context menu: the pane (its entity id) and the
/// tab's index in it.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tab, no_json)]
pub struct DuplicateTabAt {
    pub pane: EntityId,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tab, no_json)]
pub struct CloseTabAt {
    pub pane: EntityId,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tab, no_json)]
pub struct CloseOtherTabs {
    pub pane: EntityId,
    pub index: usize,
}

/// Open a folder on this Mac in a new tab of the active pane (the item
/// menu's "Open in New Tab"); `reveal` selects an item of it once listed.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tab, no_json)]
pub struct OpenInNewTab {
    pub path: PathBuf,
    pub reveal: Option<String>,
}

/// New tab at the end of a pane, on the folder it shows.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tab, no_json)]
pub struct NewTabIn {
    pub pane: EntityId,
}

/// Select the tab at `index` (0-based) in the active pane; `usize::MAX`
/// selects the last tab.
#[derive(Clone, Debug, Default, PartialEq, Action)]
#[action(namespace = tab, no_json)]
pub struct ActivateTab {
    pub index: usize,
}

macro_rules! activate {
    ($index:expr) => {
        || -> Box<dyn Action> { Box::new(ActivateTab { index: $index }) }
    };
}

pub fn key_actions() -> Vec<KeyAction> {
    use Category::TabsAndPanes as C;
    vec![
        KeyAction::new::<NewTab>("tab.new", "New tab", C).mac(&["secondary-t"]),
        KeyAction::new::<CloseTab>("tab.close", "Close tab", C).mac(&["secondary-w"]),
        KeyAction::new::<NextTab>("tab.next", "Next tab", C)
            .mac(&["ctrl-tab"])
            .hint("Also ⌘⇧]"),
        KeyAction::new::<PreviousTab>("tab.prev", "Previous tab", C)
            .mac(&["ctrl-shift-tab"])
            .hint("Also ⌘⇧["),
        // Windows keeps Alt+Tab for switching apps; F6 moves between the
        // parts of an Explorer window.
        KeyAction::new::<SwitchPane>("pane.switch", "Switch split pane", C)
            .mac(&["alt-tab"])
            .windows(&["f6"]),
        KeyAction::new::<SplitRight>("pane.split", "Split: move tab to the right pane", C),
        KeyAction::new::<OpenFolderInNewTab>("tab.open_folder", "Open folder in new tab", C)
            .mac(&["secondary-enter"]),
        KeyAction::with_builder("tab.select_1", "Select tab 1", C, activate!(0)).mac(&["ctrl-1"]),
        KeyAction::with_builder("tab.select_2", "Select tab 2", C, activate!(1)).mac(&["ctrl-2"]),
        KeyAction::with_builder("tab.select_3", "Select tab 3", C, activate!(2)).mac(&["ctrl-3"]),
        KeyAction::with_builder("tab.select_4", "Select tab 4", C, activate!(3)).mac(&["ctrl-4"]),
        KeyAction::with_builder("tab.select_5", "Select tab 5", C, activate!(4)).mac(&["ctrl-5"]),
        KeyAction::with_builder("tab.select_6", "Select tab 6", C, activate!(5)).mac(&["ctrl-6"]),
        KeyAction::with_builder("tab.select_7", "Select tab 7", C, activate!(6)).mac(&["ctrl-7"]),
        KeyAction::with_builder("tab.select_8", "Select tab 8", C, activate!(7)).mac(&["ctrl-8"]),
        KeyAction::with_builder(
            "tab.select_last",
            "Select last tab",
            C,
            activate!(usize::MAX),
        )
        .mac(&["ctrl-9"]),
    ]
}
