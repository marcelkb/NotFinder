//! App-level commands with fixed keys (not on the Keybinds page).

use gpui::actions;

actions!(
    app,
    [
        /// Quit NotFinder (⌘Q).
        Quit,
        /// Show the About panel.
        About,
        /// Open Settings (⌘,).
        OpenSettings,
        /// Hide NotFinder (⌘H).
        Hide,
        /// Hide other apps (⌥⌘H).
        HideOthers,
        /// Show all apps.
        ShowAll,
        /// Minimize the window (⌘M).
        Minimize,
        /// Zoom the window.
        Zoom,
        /// Open the first menu of the drawn menu bar (F10, off macOS).
        OpenMenuBar,
    ]
);
