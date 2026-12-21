//! The context menus in the Trash (spec 40 F33): what still makes sense for
//! an item that was thrown away (look at it, take it out, delete it), and
//! Empty Trash. Used for every item in the Trash, wherever it is listed.

use std::path::PathBuf;

use gpui::App;

use super::file_ops_menu::{
    command, folder_label, item, n_items, open_entries, open_in_new_tab, MenuFacts,
};
use crate::actions::file_ops::{Command, EmptyTrash};
use crate::ui::{MenuEntry, MenuItem};

/// Whether a menu for `targets` is one of these: all of them are in the
/// Trash.
pub fn is_for(targets: &[PathBuf]) -> bool {
    let home = nf_core::places::home_dir();
    !targets.is_empty()
        && targets
            .iter()
            .all(|path| nf_core::trash::is_in_trash(path, &home))
}

pub fn item_menu(facts: &MenuFacts, cx: &App) -> Vec<MenuEntry> {
    items(
        facts,
        crate::keymap::display_binding("file.empty_trash", cx),
    )
}

/// Right-click on the Trash's empty space, with or without items in it.
pub fn background_menu(has_items: bool, cx: &App) -> Vec<MenuEntry> {
    let key = crate::keymap::display_binding("file.empty_trash", cx);
    vec![empty_trash(key, has_items)]
}

fn empty_trash(key: Option<String>, enabled: bool) -> MenuEntry {
    let mut entry = MenuItem::new("Empty Trash…", EmptyTrash)
        .destructive()
        .enabled(enabled);
    if let Some(key) = key {
        entry = entry.hint(key);
    }
    MenuEntry::Item(entry)
}

fn items(facts: &MenuFacts, empty_key: Option<String>) -> Vec<MenuEntry> {
    let n = facts.targets.len();
    let single = n == 1;
    let new_tab = facts
        .single_folder
        .then(|| open_in_new_tab(facts))
        .flatten();
    let mut out = open_entries(facts, new_tab);
    if single {
        let mut info = MenuItem::new("Get Info", command(facts, Command::GetInfo));
        if let Some(key) = &facts.get_info_key {
            info = info.hint(key.clone());
        }
        out.push(MenuEntry::Item(info));
    }
    out.push(MenuEntry::Separator);
    // Taking it out again: Cut and Paste, or the other pane.
    out.push(item(
        n_items(n, "Copy", "Copy {n} Items"),
        facts,
        Command::Copy,
    ));
    out.push(item(
        n_items(n, "Cut", "Cut {n} Items"),
        facts,
        Command::Cut,
    ));
    out.push(item(
        n_items(n, "Copy Path", "Copy Paths"),
        facts,
        Command::CopyPath,
    ));
    if let Some(other) = &facts.other_pane {
        out.push(item(
            format!("Move to “{}”", folder_label(other)),
            facts,
            Command::MoveToOtherPane,
        ));
    }
    if single {
        out.push(item("Reveal in Finder", facts, Command::RevealInFinder));
    }
    out.push(MenuEntry::Separator);
    out.push(MenuEntry::Item(
        MenuItem::new(
            n_items(n, "Delete Immediately…", "Delete {n} Items Immediately…"),
            command(facts, Command::DeleteImmediately),
        )
        .destructive()
        .hint(crate::keymap::keystroke::display("delete")),
    ));
    out.push(empty_trash(empty_key, true));
    out
}

#[cfg(test)]
mod tests {
    use super::super::file_ops_menu::tests::{facts, labels};
    use super::*;

    #[test]
    fn items_in_the_trash_are_deleted_not_trashed() {
        let l = labels(&items(&facts(&["/Users/me/.Trash/a.txt"]), None));
        assert_eq!(
            l,
            [
                "Open",
                "Open With ›",
                "Quick Look",
                "Get Info",
                "—",
                "Copy",
                "Cut",
                "Copy Path",
                "Reveal in Finder",
                "—",
                "Delete Immediately…",
                "Empty Trash…",
            ]
        );
        let mut two = facts(&["/Users/me/.Trash/a", "/Users/me/.Trash/b"]);
        two.other_pane = Some("/Users/me/Documents".into());
        let l = labels(&items(&two, None));
        assert!(
            l.contains(&"Delete 2 Items Immediately…".to_string()),
            "{l:?}"
        );
        assert!(l.contains(&"Move to “Documents”".to_string()), "{l:?}");
        assert!(!l.iter().any(|l| l.contains("to Trash")), "{l:?}");
    }

    #[test]
    fn the_menu_is_for_items_in_the_trash_only() {
        let home = nf_core::places::home_dir();
        let trashed = home.join(".Trash/a.txt");
        let kept = home.join("a.txt");
        assert!(is_for(std::slice::from_ref(&trashed)));
        assert!(!is_for(&[trashed, kept]));
        assert!(!is_for(&[]));
    }
}
