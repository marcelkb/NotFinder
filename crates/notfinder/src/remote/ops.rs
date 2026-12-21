//! Item operations in a server or phone tab (spec 24 "Operations on a
//! server", spec 41 §5): Open, Download to Downloads, Copy, Copy Path,
//! Rename, Delete, New Folder / New File, Copy to the other pane. Everything
//! talks to the tab's `Vfs` off the main thread; a success clears a remote
//! error toast and reloads the listing, a failure shows the error toast. None
//! of it is undoable.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, AppContext, Context, Entity, Window};
use nf_core::vfs::{self, Vfs, VfsKind};
use nf_core::Entry;

use super::guard::RemoteOp;
use super::prompts::{delete_wording, DeletePrompt};
use super::transfer::{self, RemoteItems, PHONE_ROOT};
use crate::listing::Listing;
use crate::pane::location::RemoteLocation;
use crate::pane::TabLocation;
use crate::workspace::overlays::Placement;
use crate::workspace::Workspace;

/// The active tab's listing and remote folder, when it shows one.
pub fn active_remote(ws: &Workspace, cx: &App) -> Option<(Entity<Listing>, RemoteLocation)> {
    let listing = ws.active_listing(cx)?;
    match listing.read(cx).location() {
        TabLocation::Remote(remote) => Some((listing.clone(), remote.clone())),
        _ => None,
    }
}

/// The entries a command acts on: the named ones (a context menu), else
/// the selection, else the focused item.
fn targets(listing: &Entity<Listing>, names: Option<&[String]>, cx: &App) -> Vec<Entry> {
    let listing = listing.read(cx);
    if let Some(names) = names.filter(|n| !n.is_empty()) {
        return (0..listing.len())
            .filter_map(|ix| listing.entry(ix))
            .filter(|e| names.contains(&e.name))
            .cloned()
            .collect();
    }
    let selected: Vec<Entry> = listing.selected_entries().into_iter().cloned().collect();
    if !selected.is_empty() {
        return selected;
    }
    listing.focused_entry().cloned().into_iter().collect()
}

fn items_of(remote: &RemoteLocation, entries: &[Entry]) -> RemoteItems {
    RemoteItems {
        vfs: remote.vfs.clone(),
        paths: entries
            .iter()
            .map(|e| vfs::join(&remote.path, &e.name))
            .collect(),
    }
}

/// Run a remote operation on `names` (`None`: the selection).
pub fn run_op(
    ws: &mut Workspace,
    op: RemoteOp,
    names: Option<Vec<String>>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some((listing, remote)) = active_remote(ws, cx) else {
        return;
    };
    let entries = targets(&listing, names.as_deref(), cx);
    match op {
        RemoteOp::Open => open(ws, &listing, &remote, entries, window, cx),
        RemoteOp::Download => {
            if !entries.is_empty() {
                let items = items_of(&remote, &entries);
                transfer::download(items, transfer::downloads_dir(), cx).detach();
            }
        }
        RemoteOp::Copy => {
            let items = items_of(&remote, &entries);
            super::clipboard::copy(items.vfs, items.paths, cx);
        }
        RemoteOp::CopyPath => copy_paths(&remote, &entries, cx),
        RemoteOp::Rename => {
            if let Some(entry) = entries.first() {
                let name = entry.name.clone();
                listing.update(cx, |l, cx| l.start_rename_named(&name, cx));
            }
        }
        RemoteOp::Delete => confirm_delete(ws, listing, remote, entries, window, cx),
        RemoteOp::NewFolder => new_item(listing, remote, true, cx),
        RemoteOp::NewFile => new_item(listing, remote, false, cx),
        RemoteOp::Paste => {
            // Into the named folder (a folder's menu), else this folder.
            let dest = match entries.as_slice() {
                [folder] if folder.is_dir && names.is_some() => RemoteLocation {
                    vfs: remote.vfs.clone(),
                    path: vfs::join(&remote.path, &folder.name),
                },
                _ => remote,
            };
            super::paste::paste_into_remote(dest, cx);
        }
        RemoteOp::CopyToOtherPane => {
            let Some(folder) = other_mac_pane(ws, cx) else {
                return;
            };
            if !entries.is_empty() {
                let items = items_of(&remote, &entries);
                super::paste::download_into(cx.entity().downgrade(), items, folder, cx);
            }
        }
        RemoteOp::ShowMenu => {
            let pane = ws.active_pane().clone();
            let item = listing.read(cx).selection().focused();
            let at = window.mouse_position();
            super::menu::show(ws, &pane, at, item, window, cx);
        }
    }
}

/// In split view, the other pane's folder when it is a Mac folder.
pub fn other_mac_pane(ws: &Workspace, cx: &App) -> Option<PathBuf> {
    let panes = ws.panes();
    if panes.len() < 2 {
        return None;
    }
    let active = ws.active_pane();
    let other = panes.iter().find(|p| *p != active)?;
    other
        .read(cx)
        .active_tab()
        .read(cx)
        .location()
        .local_path()
        .map(|p| p.to_path_buf())
}

/// Open: one folder goes into it, more open as tabs; files are downloaded
/// into ~/Downloads and opened (spec 24 "Open a file").
fn open(
    ws: &mut Workspace,
    listing: &Entity<Listing>,
    remote: &RemoteLocation,
    entries: Vec<Entry>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let (folders, files): (Vec<Entry>, Vec<Entry>) = entries.into_iter().partition(|e| e.is_dir);
    if let ([folder], true) = (folders.as_slice(), files.is_empty()) {
        if let Some(location) = listing.read(cx).location().child(&folder.name) {
            ws.active_tab(cx)
                .update(cx, |tab, cx| tab.navigate(location, None, cx));
        }
        return;
    }
    for folder in folders {
        let location = TabLocation::Remote(RemoteLocation {
            vfs: remote.vfs.clone(),
            path: vfs::join(&remote.path, &folder.name),
        });
        ws.active_pane().clone().update(cx, |pane, cx| {
            pane.insert_tab(pane.tab_count(), location, window, cx)
        });
    }
    for file in files {
        open_file(remote, &file, cx);
    }
}

/// Open a remote file: download a fresh copy into ~/Downloads and open it.
/// (Folders are navigated into by the listing itself.)
pub fn open_file(remote: &RemoteLocation, entry: &Entry, cx: &mut App) {
    transfer::download_and_open(items_of(remote, std::slice::from_ref(entry)), cx);
}

fn copy_paths(remote: &RemoteLocation, entries: &[Entry], cx: &mut App) {
    if entries.is_empty() {
        return;
    }
    let text: Vec<String> = entries
        .iter()
        .map(|e| vfs::join(&remote.path, &e.name))
        .collect();
    crate::platform::pasteboard::write_text(&text.join("\n"));
    let notice = if text.len() == 1 {
        "Path copied".to_string()
    } else {
        format!("{} paths copied", text.len())
    };
    crate::notices::show(cx, notice);
}

/// Run `work` off the main thread; on success reload `listing` and select
/// the name it returns, on failure show "<place>: <reason>".
fn run(
    listing: Entity<Listing>,
    place: String,
    work: impl FnOnce() -> io::Result<Option<String>> + Send + 'static,
    then_rename: bool,
    cx: &mut App,
) {
    let task = cx.background_executor().spawn(async move { work() });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            match &result {
                Ok(_) => super::errors::clear(cx),
                Err(e) => super::errors::show(cx, &place, e),
            }
            listing.update(cx, |l, cx| {
                l.reload(cx);
                if let Ok(Some(name)) = result {
                    if then_rename {
                        l.rename_when_listed(name, cx);
                    } else {
                        l.select_names(vec![name], cx);
                    }
                }
            });
        })
        .ok();
    })
    .detach();
}

/// New Folder / New File: "untitled folder" ("untitled file"), numbered
/// " 2", " 3", … against the folder's current content; then renamed
/// inline, as in Mac folders.
fn new_item(listing: Entity<Listing>, remote: RemoteLocation, folder: bool, cx: &mut App) {
    if transfer::is_phone_root(&remote) {
        crate::notices::show(cx, PHONE_ROOT);
        return;
    }
    let base = if folder {
        "untitled folder"
    } else {
        "untitled file"
    };
    let (vfs, dir) = (remote.vfs.clone(), remote.path.clone());
    let place = vfs.display_name();
    let work = move || {
        let taken = vfs.list(&dir)?;
        let name = nf_remote::untitled_name(base, |n| taken.iter().any(|e| e.name == n))
            .ok_or_else(|| io::Error::other("There are too many untitled items here."))?;
        if folder {
            vfs.create_dir(&dir, &name)?;
        } else {
            vfs.create_file(&dir, &name)?;
        }
        Ok(Some(name))
    };
    run(listing, place, work, true, cx);
}

/// Commit an inline rename in a remote tab (called by the listing). Only
/// within the folder; a name another item already has is refused (phones
/// would happily keep both).
pub fn rename(
    listing: Entity<Listing>,
    remote: RemoteLocation,
    old: String,
    new_name: String,
    cx: &mut App,
) {
    if transfer::is_phone_root(&remote) {
        crate::notices::show(
            cx,
            "Storages are fixed by the phone and can\u{2019}t be renamed.",
        );
        return;
    }
    if new_name == old || new_name.trim().is_empty() {
        return;
    }
    if let Some(problem) = nf_remote::name_problem(&new_name) {
        let message = if new_name.contains('/') && remote.vfs.kind() == VfsKind::Phone {
            "Phone items can only be renamed within their folder."
        } else {
            problem
        };
        crate::notices::show(cx, message);
        return;
    }
    let (vfs, dir) = (remote.vfs.clone(), remote.path.clone());
    let place = vfs.display_name();
    let work = move || {
        if vfs.list(&dir)?.iter().any(|e| e.name == new_name) {
            return Err(nf_remote::RemoteError::AlreadyExists { name: new_name }.into());
        }
        let new_path = vfs.rename(&vfs::join(&dir, &old), &new_name)?;
        Ok(Some(vfs::file_name(&new_path).to_string()))
    };
    run(listing, place, work, false, cx);
}

/// Delete from the server or phone, after an honest confirmation. Items go
/// one after another; the first failure stops the rest.
fn confirm_delete(
    ws: &mut Workspace,
    listing: Entity<Listing>,
    remote: RemoteLocation,
    entries: Vec<Entry>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(first) = entries.first() else {
        return;
    };
    let phone = remote.vfs.kind() == VfsKind::Phone;
    if transfer::is_phone_root(&remote) {
        crate::notices::show(
            cx,
            "Storages are fixed by the phone and can\u{2019}t be deleted.",
        );
        return;
    }
    let place = remote.vfs.display_name();
    let (title, detail) = delete_wording(entries.len(), &first.name, &place, phone);
    let paths: Vec<String> = entries
        .iter()
        .map(|e| vfs::join(&remote.path, &e.name))
        .collect();
    let prompt = cx.new(|cx| {
        DeletePrompt::new(
            title,
            detail,
            move |_, _, cx| delete(listing.clone(), remote.vfs.clone(), paths.clone(), cx),
            cx,
        )
    });
    ws.show_overlay(prompt, Placement::Modal, window, cx);
}

fn delete(listing: Entity<Listing>, vfs: Arc<dyn Vfs>, paths: Vec<String>, cx: &mut App) {
    let place = vfs.display_name();
    let count = paths.len();
    let work = move || {
        for path in &paths {
            vfs.delete(path)?;
        }
        log::info!("deleted {count} item(s) on {}", vfs.display_name());
        Ok(None)
    };
    run(listing, place, work, false, cx);
}
