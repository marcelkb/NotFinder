//! The context menus of server and phone tabs (spec 21 "SFTP menus", spec
//! 41 §5): only what works there. Items: Open / Open (Download), Download
//! to Downloads, Copy, Copy Path, Copy to the other pane's Mac folder,
//! Rename, Delete from Server / Phone; the background: Paste (uploads Mac
//! files), New Folder, New File. Shown with the shared menu widget.

use gpui::{AppContext, Context, Entity, Pixels, Point, Window};

use super::guard::RemoteOp;
use crate::actions::remote::RemoteCommand;
use crate::pane::Pane;
use crate::ui::menu::ContextMenu;
use crate::ui::{MenuEntry, MenuItem};
use crate::workspace::overlays::Placement;
use crate::workspace::Workspace;

/// What the menus depend on.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The items the menu acts on (names in the tab's folder).
    pub names: Vec<String>,
    /// The single target is a folder.
    pub single_folder: bool,
    pub phone: bool,
    /// At a phone's storage list (nothing can be created or changed).
    pub phone_root: bool,
    /// Mac files on the pasteboard.
    pub pasteboard_files: usize,
    /// The other pane's Mac folder name, in split view.
    pub other_pane: Option<String>,
}

fn cmd(op: RemoteOp, facts: &Facts) -> RemoteCommand {
    RemoteCommand {
        op,
        names: facts.names.clone(),
    }
}

fn item(label: impl Into<gpui::SharedString>, op: RemoteOp, facts: &Facts) -> MenuItem {
    MenuItem::new(label, cmd(op, facts))
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        one.to_string()
    } else {
        many.replace("{n}", &n.to_string())
    }
}

/// The item menu.
pub fn item_menu(facts: &Facts) -> Vec<MenuEntry> {
    let n = facts.names.len();
    let single = n == 1;
    let open = match (single, facts.single_folder) {
        (true, true) => "Open".to_string(),
        (true, false) => "Open (Download)".to_string(),
        _ => format!("Open {n} Items"),
    };
    let mut out: Vec<MenuEntry> = vec![
        item(open, RemoteOp::Open, facts).into(),
        item("Download to Downloads", RemoteOp::Download, facts).into(),
        MenuEntry::Separator,
        item(count(n, "Copy", "Copy {n} Items"), RemoteOp::Copy, facts)
            .hint(crate::keymap::keystroke::display("secondary-c"))
            .into(),
        item(
            count(n, "Copy Path", "Copy Paths"),
            RemoteOp::CopyPath,
            facts,
        )
        .into(),
    ];
    if let Some(other) = &facts.other_pane {
        out.push(
            item(
                format!("Copy to \u{201c}{other}\u{201d}"),
                RemoteOp::CopyToOtherPane,
                facts,
            )
            .into(),
        );
    }
    if single && facts.single_folder && facts.pasteboard_files > 0 && !facts.phone_root {
        let label = count(
            facts.pasteboard_files,
            "Paste 1 Item Into Folder",
            "Paste {n} Items Into Folder",
        );
        out.push(item(label, RemoteOp::Paste, facts).into());
    }
    if !facts.phone_root {
        out.push(MenuEntry::Separator);
        if single {
            out.push(item("Rename", RemoteOp::Rename, facts).into());
        }
        let place = if facts.phone { "Phone" } else { "Server" };
        let delete = if single {
            format!("Delete from {place}\u{2026}")
        } else {
            format!("Delete {n} Items from {place}\u{2026}")
        };
        out.push(MenuEntry::Separator);
        out.push(
            item(delete, RemoteOp::Delete, facts)
                .destructive()
                .hint(crate::keymap::keystroke::display("secondary-backspace"))
                .into(),
        );
        out.push(MenuEntry::Separator);
        out.extend(new_items(facts));
    }
    crate::ui::menu_model::tidy(out)
}

fn new_items(facts: &Facts) -> [MenuEntry; 2] {
    let facts = Facts {
        names: Vec::new(),
        ..facts.clone()
    };
    [
        item("New Folder", RemoteOp::NewFolder, &facts)
            .enabled(!facts.phone_root)
            .into(),
        item("New File", RemoteOp::NewFile, &facts)
            .enabled(!facts.phone_root)
            .into(),
    ]
}

/// The background menu.
pub fn background_menu(facts: &Facts) -> Vec<MenuEntry> {
    let mut out = Vec::new();
    if facts.pasteboard_files > 0 && !facts.phone_root {
        let label = count(facts.pasteboard_files, "Paste 1 Item", "Paste {n} Items");
        out.push(item(label, RemoteOp::Paste, facts).into());
        out.push(MenuEntry::Separator);
    }
    out.extend(new_items(facts));
    out
}

/// A right-click in a remote tab of `pane` (`item`: the row under the
/// pointer). The menu acts on the selection when the row is part of it,
/// else on the row alone.
pub fn show(
    ws: &mut Workspace,
    pane: &Entity<Pane>,
    position: Point<Pixels>,
    item: Option<usize>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(listing) = pane.read(cx).active_listing(cx) else {
        return;
    };
    let crate::pane::TabLocation::Remote(remote) = listing.read(cx).location().clone() else {
        return;
    };
    listing.update(cx, |l, cx| l.cancel_rename(cx));
    let (names, menu_target, single_folder) = {
        let l = listing.read(cx);
        match item.and_then(|ix| l.entry(ix).map(|e| (ix, e))) {
            Some((ix, _)) if l.selection().is_selected(ix) => {
                let selected = l.selected_entries();
                let single_folder = selected.len() == 1 && selected[0].is_dir;
                let names = selected.iter().map(|e| e.name.clone()).collect();
                (names, None, single_folder)
            }
            Some((ix, entry)) => (vec![entry.name.clone()], Some(ix), entry.is_dir),
            None => (Vec::new(), None, false),
        }
    };
    listing.update(cx, |l, cx| l.set_menu_target(menu_target, cx));
    let facts = Facts {
        names,
        single_folder,
        phone: remote.vfs.kind() == nf_core::vfs::VfsKind::Phone,
        phone_root: super::transfer::is_phone_root(&remote),
        pasteboard_files: crate::platform::pasteboard::read_files().len(),
        other_pane: super::ops::other_mac_pane(ws, cx).map(|p| nf_core::entry::display_name(&p)),
    };
    let entries = if facts.names.is_empty() {
        background_menu(&facts)
    } else {
        item_menu(&facts)
    };
    let clear = listing.downgrade();
    let focus = window.focused(cx);
    let menu = cx.new(|cx| {
        ContextMenu::new(entries, position, cx)
            .hints_for(focus)
            .on_dismiss(move |cx| {
                clear.update(cx, |l, cx| l.set_menu_target(None, cx)).ok();
            })
    });
    ws.show_overlay(menu, Placement::At(Point::default()), window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                MenuEntry::Item(i) => i.label.to_string(),
                MenuEntry::Separator => "—".into(),
                MenuEntry::Header(h) => h.to_string(),
                MenuEntry::Submenu { label, .. } => format!("{label} ›"),
            })
            .collect()
    }

    fn facts(names: &[&str]) -> Facts {
        Facts {
            names: names.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn server_file_menu() {
        assert_eq!(
            labels(&item_menu(&facts(&["a.txt"]))),
            [
                "Open (Download)",
                "Download to Downloads",
                "—",
                "Copy",
                "Copy Path",
                "—",
                "Rename",
                "—",
                "Delete from Server…",
                "—",
                "New Folder",
                "New File"
            ]
        );
    }

    #[test]
    fn phone_menus_and_the_storage_list() {
        let mut f = facts(&["DCIM", "Music"]);
        f.phone = true;
        f.other_pane = Some("Desktop".into());
        let l = labels(&item_menu(&f));
        assert!(l.contains(&"Open 2 Items".to_string()));
        assert!(l.contains(&"Delete 2 Items from Phone…".to_string()));
        assert!(l.contains(&"Copy to \u{201c}Desktop\u{201d}".to_string()));
        assert!(!l.contains(&"Rename".to_string()));
        // Storages can't be renamed, deleted or created in.
        f.phone_root = true;
        let l = labels(&item_menu(&f));
        assert!(!l.iter().any(|s| s.starts_with("Delete") || s == "Rename"));
        let bg = background_menu(&Facts {
            phone_root: true,
            pasteboard_files: 2,
            ..Default::default()
        });
        assert_eq!(labels(&bg), ["New Folder", "New File"]);
        assert!(bg
            .iter()
            .all(|e| matches!(e, MenuEntry::Item(i) if !i.enabled)));
    }

    #[test]
    fn background_menu_pastes_mac_files() {
        let f = Facts {
            pasteboard_files: 3,
            ..Default::default()
        };
        assert_eq!(
            labels(&background_menu(&f)),
            ["Paste 3 Items", "—", "New Folder", "New File"]
        );
        let mut folder = facts(&["www"]);
        folder.single_folder = true;
        folder.pasteboard_files = 1;
        let l = labels(&item_menu(&folder));
        assert_eq!(l[0], "Open");
        assert!(l.contains(&"Paste 1 Item Into Folder".to_string()));
    }
}
