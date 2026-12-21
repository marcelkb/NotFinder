//! ⌘V, Paste Into Folder and drops between the Mac and servers or phones
//! (spec 41 §6, §7): uploads into remote folders, downloads of remembered
//! or dragged remote items into Mac folders. Afterwards the destination is
//! re-listed and the placed items are selected wherever it is shown
//! (spec 40 F09), and "Copied N items" flashes in the status bar.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Context, WeakEntity};
use nf_core::vfs::Vfs;

use super::clipboard::{self, Paste};
use super::transfer::{self, RemoteItems};
use crate::pane::location::RemoteLocation;
use crate::pane::TabLocation;
use crate::workspace::Workspace;

/// A paste in the active tab (⌘V, ⌥⌘V). Returns `false` when it is an
/// ordinary Mac paste the file-operation code should run.
pub fn paste_here(ws: &mut Workspace, cx: &mut Context<Workspace>) -> bool {
    let location = ws.active_tab(cx).read(cx).location().clone();
    match location {
        TabLocation::Remote(remote) => {
            paste_into_remote(remote, cx);
            true
        }
        TabLocation::Local(folder) => paste_into_mac(folder, cx),
        _ => false,
    }
}

/// Paste into the Mac folder `folder` (the active tab's, or a folder's
/// "Paste Into Folder"). Returns `false` for an ordinary Mac paste.
pub fn paste_into_mac(folder: PathBuf, cx: &mut Context<Workspace>) -> bool {
    let remembered = clipboard::remembered(cx);
    // Mac files win; only read the pasteboard when it matters.
    if remembered.is_none() {
        return false;
    }
    let mac_files = crate::platform::pasteboard::read_files();
    match clipboard::decide(mac_files, true, false) {
        Paste::Download => {
            if let Some(items) = remembered {
                download_into(cx.entity().downgrade(), items, folder, cx);
            }
            true
        }
        _ => false,
    }
}

/// Paste into a server or phone folder: upload the Mac files on the
/// pasteboard (always copies; the Mac originals stay, even after ⌘X).
pub fn paste_into_remote(dest: RemoteLocation, cx: &mut Context<Workspace>) {
    let mac_files = crate::platform::pasteboard::read_files();
    let remembered = clipboard::remembered(cx).is_some();
    match clipboard::decide(mac_files, remembered, true) {
        Paste::Upload(files) => upload_into(cx.entity().downgrade(), files, dest, cx),
        Paste::RefuseRemoteToRemote => transfer::refuse_remote_to_remote(cx),
        _ => crate::notices::show(cx, "Nothing to paste"),
    }
}

/// Download `items` into the Mac folder `folder`, then select them there.
pub fn download_into(ws: WeakEntity<Workspace>, items: RemoteItems, folder: PathBuf, cx: &mut App) {
    let task = transfer::download(items, folder.clone(), cx);
    cx.spawn(async move |cx| {
        let placed = task.await;
        cx.update(|cx| {
            if placed.is_empty() {
                return;
            }
            flash_copied(placed.len(), cx);
            ws.update(cx, |ws, cx| select_in_mac_panes(ws, &folder, &placed, cx))
                .ok();
        })
        .ok();
    })
    .detach();
}

/// Upload Mac files into `dest`, then re-list and select them in every
/// pane that shows that remote folder.
pub fn upload_into(
    ws: WeakEntity<Workspace>,
    files: Vec<PathBuf>,
    dest: RemoteLocation,
    cx: &mut App,
) {
    let (vfs, dir) = (dest.vfs.clone(), dest.path.clone());
    let task = transfer::upload(files, dest, cx);
    cx.spawn(async move |cx| {
        let placed = task.await;
        cx.update(|cx| {
            let names: Vec<String> = placed
                .iter()
                .map(|p| nf_core::vfs::file_name(p).to_string())
                .collect();
            if !names.is_empty() {
                flash_copied(names.len(), cx);
            }
            ws.update(cx, |ws, cx| refresh_remote_panes(ws, &vfs, &dir, names, cx))
                .ok();
        })
        .ok();
    })
    .detach();
}

fn flash_copied(count: usize, cx: &mut App) {
    let text = if count == 1 {
        "Copied 1 item".to_string()
    } else {
        format!("Copied {count} items")
    };
    crate::status_bar::flash(cx, text, crate::status_bar::FLASH_DURATION);
}

/// Re-list every pane showing the Mac folder `folder` and select `placed`.
fn select_in_mac_panes(
    ws: &mut Workspace,
    folder: &std::path::Path,
    placed: &[PathBuf],
    cx: &mut Context<Workspace>,
) {
    let names: Vec<String> = placed
        .iter()
        .filter(|p| p.parent() == Some(folder))
        .map(|p| nf_core::entry::display_name(p))
        .collect();
    for pane in ws.panes().to_vec() {
        let Some(listing) = pane.read(cx).active_listing(cx) else {
            continue;
        };
        if listing.read(cx).location().local_path() != Some(folder) {
            continue;
        }
        let names = names.clone();
        listing.update(cx, |l, cx| {
            l.reload(cx);
            l.select_names(names, cx);
        });
    }
}

/// Re-list every pane showing the remote folder `dir` of `vfs` and select
/// `names` there.
fn refresh_remote_panes(
    ws: &mut Workspace,
    vfs: &Arc<dyn Vfs>,
    dir: &str,
    names: Vec<String>,
    cx: &mut Context<Workspace>,
) {
    for pane in ws.panes().to_vec() {
        let Some(listing) = pane.read(cx).active_listing(cx) else {
            continue;
        };
        let shows = matches!(
            listing.read(cx).location(),
            TabLocation::Remote(r) if Arc::ptr_eq(&r.vfs, vfs) && r.path == dir
        );
        if shows {
            let names = names.clone();
            listing.update(cx, |l, cx| {
                l.reload(cx);
                l.select_names(names, cx);
            });
        }
    }
}
