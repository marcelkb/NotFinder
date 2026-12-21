//! Navigation (spec 35 §2, spec 11 "Per-tab history").

use gpui::actions;

use nf_core::places::StandardPlace;

use crate::keymap::{Category, KeyAction};

actions!(
    nav,
    [
        /// Open the focused item: enter a folder, open a file, launch an app.
        Open,
        /// Go to the enclosing folder and select the folder you came from.
        GoToParent,
        GoBack,
        GoForward,
        /// Edit the path ("Go to folder…").
        GoToFolder,
        GoHome,
        GoDesktop,
        GoDownloads,
        GoDocuments,
        GoApplications,
        /// The root of the startup disk ("Macintosh HD").
        GoComputer,
        /// The files opened lately (spec 40 F27).
        GoRecents,
        /// Everything in the Trash (spec 40 F33).
        GoTrash,
        /// What takes up the space in the home folder (spec 40 F28).
        GoDiskUsage,
        /// The duplicate files in the home folder (spec 40 F29).
        GoDuplicates,
        /// Re-list the current folder.
        Refresh,
    ]
);

pub fn key_actions() -> Vec<KeyAction> {
    use Category::Navigation as C;
    vec![
        KeyAction::new::<Open>("nav.open", "Open", C)
            .mac(&["cmd-down"])
            .windows(&["enter", "cmd-down"]),
        KeyAction::new::<GoToParent>("nav.parent", "Enclosing folder", C)
            .mac(&["cmd-up"])
            .windows(&["alt-up"])
            .hint("Also ⌫"),
        KeyAction::new::<GoBack>("nav.back", "Back", C)
            .mac(&["cmd-["])
            .windows(&["backspace", "alt-left"]),
        KeyAction::new::<GoForward>("nav.forward", "Forward", C)
            .mac(&["cmd-]"])
            .windows(&["alt-right"]),
        KeyAction::new::<GoToFolder>("nav.goto", "Go to folder…", C)
            .mac(&["cmd-shift-g", "cmd-l"])
            .windows(&["cmd-l", "cmd-shift-g"]),
        KeyAction::new::<GoHome>("nav.home", "Go to Home", C).mac(&["cmd-shift-h"]),
        KeyAction::new::<GoDesktop>("nav.desktop", "Go to Desktop", C).mac(&["cmd-shift-d"]),
        KeyAction::new::<GoDownloads>("nav.downloads", "Go to Downloads", C).mac(&["alt-cmd-l"]),
        KeyAction::new::<GoDocuments>("nav.documents", "Go to Documents", C).mac(&["cmd-shift-o"]),
        KeyAction::new::<GoApplications>("nav.applications", "Go to Applications", C)
            .mac(&["cmd-shift-a"])
            .only_if(|| StandardPlace::Applications.path().is_some()),
        KeyAction::new::<GoComputer>("nav.computer", "Go to Computer", C).mac(&["cmd-shift-c"]),
        KeyAction::new::<GoRecents>("nav.recents", "Go to Recents", C).mac(&["cmd-shift-f"]),
        KeyAction::new::<GoTrash>("nav.trash", "Go to Trash", C),
        KeyAction::new::<GoDiskUsage>("nav.disk_usage", "Go to Disk Usage", C),
        KeyAction::new::<GoDuplicates>("nav.duplicates", "Find Duplicates", C),
        KeyAction::new::<Refresh>("nav.refresh", "Refresh", C)
            .mac(&["cmd-r"])
            .windows(&["f5"]),
    ]
}
