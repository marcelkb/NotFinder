//! Fixed (non-rebindable) keys (spec 35 §4). They are registered before
//! the rebindable actions, so a user binding on the same key wins.
//!
//! Add a fixed key for your area by adding a line to [`fixed_bindings`].
//! `secondary-` is ⌘ on macOS and Ctrl elsewhere; macOS-only habits are in
//! [`macos_habits`], Windows' in [`windows_habits`].

use gpui::Action;

use crate::actions::{app, listing, navigation, selection, tabs};
use crate::ui::text_input as input;

pub struct FixedKey {
    pub keystroke: &'static str,
    /// GPUI key-context predicate; `None` applies everywhere.
    pub context: Option<&'static str>,
    pub action: Box<dyn Action>,
}

fn key(keystroke: &'static str, context: Option<&'static str>, action: impl Action) -> FixedKey {
    FixedKey {
        keystroke,
        context,
        action: Box::new(action),
    }
}

/// Context of the focused file list.
pub const LISTING: Option<&str> = Some("Listing");
/// Anywhere in a browser window except text fields.
pub const BROWSER: Option<&str> = Some("!TextInput");
/// A focused text field (`ui::TextInput`).
pub const TEXT: Option<&str> = Some("TextInput");

/// `return_opens`: ↩ opens the selection instead of renaming it (the
/// "Return opens items" preference, always on in the Windows Explorer
/// preset; see [`super::return_opens_items`]).
pub fn fixed_bindings(return_opens: bool) -> Vec<FixedKey> {
    let mut keys = vec![
        // App level (always).
        key("secondary-q", None, app::Quit),
        key("secondary-,", None, app::OpenSettings),
        // The file list.
        key("up", LISTING, selection::SelectPrevious),
        key("down", LISTING, selection::SelectNext),
        key("shift-up", LISTING, selection::ExtendPrevious),
        key("shift-down", LISTING, selection::ExtendNext),
        key("home", LISTING, selection::SelectFirst),
        key("end", LISTING, selection::SelectLast),
        key("shift-home", LISTING, selection::ExtendFirst),
        key("shift-end", LISTING, selection::ExtendLast),
        key("pageup", LISTING, selection::PageUp),
        key("pagedown", LISTING, selection::PageDown),
        key("shift-pageup", LISTING, selection::ExtendPageUp),
        key("shift-pagedown", LISTING, selection::ExtendPageDown),
        key("escape", LISTING, selection::ClearSelection),
        key("left", LISTING, listing::SelectLeft),
        key("right", LISTING, listing::SelectRight),
        key("shift-left", LISTING, listing::ExtendLeft),
        key("shift-right", LISTING, listing::ExtendRight),
        key("backspace", LISTING, navigation::GoToParent),
        // Preview (spec 32 §5).
        key("space", BROWSER, crate::actions::preview::TogglePreview),
        key("shift-space", BROWSER, crate::actions::preview::QuickLook),
        key("delete", LISTING, crate::actions::file_ops::MoveToTrash),
    ];
    keys.extend([
        key("backspace", TEXT, input::Backspace),
        key("delete", TEXT, input::Delete),
        key("left", TEXT, input::Left),
        key("right", TEXT, input::Right),
        key("shift-left", TEXT, input::SelectLeft),
        key("shift-right", TEXT, input::SelectRight),
        key("home", TEXT, input::Home),
        key("end", TEXT, input::End),
        key("secondary-a", TEXT, input::SelectAll),
        key("secondary-c", TEXT, input::Copy),
        key("secondary-x", TEXT, input::Cut),
        key("secondary-v", TEXT, input::Paste),
        key("enter", TEXT, input::Submit),
        key("escape", TEXT, input::Cancel),
    ]);
    if cfg!(target_os = "macos") {
        keys.extend(macos_habits());
    } else {
        keys.extend(windows_habits());
    }
    keys.extend(crate::palette::fixed_keys());
    if return_opens {
        keys.push(key("enter", LISTING, navigation::Open));
    } else {
        keys.push(key("enter", LISTING, crate::actions::file_ops::Rename));
    }
    keys
}

/// Whether `keystroke` is one of this platform's fixed keys.
pub fn is_fixed(keystroke: &str) -> bool {
    fixed_bindings(false)
        .iter()
        .any(|k| k.keystroke == keystroke)
}

/// ⌘H hides the app, ⌘M minimizes, ⌘{ ⌘} switch tabs like Safari; in
/// text, ⌥ moves by word and ⌘ to the line's ends.
fn macos_habits() -> Vec<FixedKey> {
    vec![
        key("cmd-h", None, app::Hide),
        key("alt-cmd-h", None, app::HideOthers),
        key("cmd-m", None, app::Minimize),
        key("cmd-}", BROWSER, tabs::NextTab),
        key("cmd-{", BROWSER, tabs::PreviousTab),
        key("alt-left", TEXT, input::WordLeft),
        key("alt-right", TEXT, input::WordRight),
        key("alt-shift-left", TEXT, input::SelectWordLeft),
        key("alt-shift-right", TEXT, input::SelectWordRight),
        key("cmd-left", TEXT, input::Home),
        key("cmd-right", TEXT, input::End),
        key("cmd-shift-left", TEXT, input::SelectHome),
        key("cmd-shift-right", TEXT, input::SelectEnd),
    ]
}

/// F10 opens the menu bar; in text, Ctrl moves by word and Shift+Home /
/// Shift+End select to the line's ends.
fn windows_habits() -> Vec<FixedKey> {
    vec![
        key("f10", None, app::OpenMenuBar),
        key("ctrl-left", TEXT, input::WordLeft),
        key("ctrl-right", TEXT, input::WordRight),
        key("ctrl-shift-left", TEXT, input::SelectWordLeft),
        key("ctrl-shift-right", TEXT, input::SelectWordRight),
        key("shift-home", TEXT, input::SelectHome),
        key("shift-end", TEXT, input::SelectEnd),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn also_hints_name_only_this_platforms_fixed_keys() {
        let registry = crate::actions::registry();
        let hint = |id: &str| registry.iter().find(|a| a.id == id).unwrap().also_hint();
        let backspace = crate::keymap::keystroke::in_prose("backspace");
        assert_eq!(hint("nav.parent"), Some(format!("Also {backspace}")));
        // ⌘⇧] / ⌘⇧[ switch tabs on macOS only.
        assert_eq!(hint("tab.next").is_some(), cfg!(target_os = "macos"));
        for action in &registry {
            if let Some(key) = action.also {
                assert_eq!(action.also_hint().is_some(), is_fixed(key), "{}", action.id);
            }
        }
    }

    fn enter_in_listing(return_opens: bool) -> &'static str {
        fixed_bindings(return_opens)
            .into_iter()
            .find(|k| k.keystroke == "enter" && k.context == LISTING)
            .map(|k| k.action.name())
            .expect("↩ is bound in the listing")
    }

    #[test]
    fn every_fixed_key_parses() {
        let all = fixed_bindings(false)
            .into_iter()
            .chain(macos_habits())
            .chain(windows_habits());
        for fixed in all {
            assert!(
                gpui::Keystroke::parse(fixed.keystroke).is_ok(),
                "{:?}",
                fixed.keystroke
            );
        }
    }

    #[test]
    fn return_renames_or_opens() {
        assert_eq!(enter_in_listing(false), "file::Rename");
        assert_eq!(enter_in_listing(true), "nav::Open");
    }
}
