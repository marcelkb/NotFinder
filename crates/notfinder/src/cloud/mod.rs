//! Cloud drives in the file area (docs/specs/23-cloud-drives.md): sync
//! badges for listing items, the item-menu entries Download Now /
//! Download Contents / Free Up Space / Sync Now, and their handlers, which
//! run the bundled `nf-cloud` helper (`jobs.rs`, `sync.rs`).
//!
//! For the file views: [`badge`] says which badge an item gets. For the
//! item menu: [`menu_entries`]; for the background menu:
//! [`background_entries`]; for Refresh (⌘R): [`refresh_syncs`]. Without the
//! helper (development builds) the actions are hidden; badges still show.

mod jobs;
mod sync;
mod watch;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::{prelude::*, App, Context, Div, Global, Stateful};
use nf_core::cloud::{CloudKind, StatusCache, STATUS_CACHE_CAP, STATUS_TTL};

use crate::actions::cloud as act;
use crate::ui::MenuEntry;
use crate::workspace::Workspace;

/// The badge drawn at the bottom-right corner of an item's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // the file views draw these
pub enum CloudBadge {
    /// Blue disc with a downward arrow: the contents are in the cloud.
    OnlineOnly,
    /// Amber: NotFinder is downloading or evicting the item right now.
    Working,
}

struct CloudState {
    helper: Option<PathBuf>,
    /// Items with a download or eviction in progress.
    busy: HashSet<PathBuf>,
    dataless: StatusCache<bool>,
    home: PathBuf,
    /// The running Sync Now watch; a newer one ends the older.
    sync_generation: u64,
}

impl Global for CloudState {}

fn ensure(cx: &mut App) {
    if !cx.has_global::<CloudState>() {
        cx.set_global(CloudState {
            helper: crate::platform::cloud_helper::find_helper(),
            busy: HashSet::new(),
            dataless: StatusCache::new(STATUS_TTL, STATUS_CACHE_CAP),
            home: nf_core::places::home_dir(),
            sync_generation: 0,
        });
    }
}

fn next_sync_generation(cx: &mut App) -> u64 {
    ensure(cx);
    let state = cx.global_mut::<CloudState>();
    state.sync_generation += 1;
    state.sync_generation
}

fn is_current_sync(cx: &App, generation: u64) -> bool {
    cx.try_global::<CloudState>()
        .is_some_and(|s| s.sync_generation == generation)
}

/// The sync badge for a listing item, read lazily at draw time (spec 23
/// "Sync badges"): only items under a cloud root are checked, with one
/// local `lstat`, cached for about 3 s. Folders never get the online-only
/// badge; anything being downloaded or evicted gets [`CloudBadge::Working`].
#[allow(dead_code)] // the file views call this
pub fn badge(path: &Path, is_dir: bool, cx: &mut App) -> Option<CloudBadge> {
    ensure(cx);
    let state = cx.global::<CloudState>();
    if state.busy.contains(path) {
        return Some(CloudBadge::Working);
    }
    if is_dir || !nf_core::cloud::is_cloud_path(path, &state.home) {
        return None;
    }
    let now = Instant::now();
    let dataless = match state.dataless.get(path, now) {
        Some(dataless) => dataless,
        None => {
            let dataless = nf_core::cloud::is_dataless(path).unwrap_or(false);
            cx.global_mut::<CloudState>()
                .dataless
                .insert(path.to_path_buf(), dataless, now);
            dataless
        }
    };
    dataless.then_some(CloudBadge::OnlineOnly)
}

/// Whether the cloud helper is bundled (cloud actions are hidden without).
#[allow(dead_code)] // Refresh / Sync Now check this
pub fn helper_available(cx: &mut App) -> bool {
    ensure(cx);
    cx.global::<CloudState>().helper.is_some()
}

/// The cloud entries of the listing's item menu for a single local item
/// (spec 23, spec 21 group 4): Download Now (an online-only file),
/// Download Contents (a folder), Free Up Space (a downloaded iCloud
/// file), Free Up Space in Folder (an iCloud folder). Empty outside cloud
/// stores or without the helper.
pub fn menu_entries(path: &Path, is_dir: bool, cx: &mut App) -> Vec<MenuEntry> {
    ensure(cx);
    let state = cx.global::<CloudState>();
    if state.helper.is_none() {
        return Vec::new();
    }
    let Some(root) = nf_core::cloud::cloud_root(path, &state.home) else {
        return Vec::new();
    };
    let icloud = root.kind == CloudKind::ICloud;
    let path = path.to_path_buf();
    let mut out = Vec::new();
    if is_dir {
        out.push(MenuEntry::item(
            "Sync Now",
            act::SyncNow { path: path.clone() },
        ));
        out.push(MenuEntry::item(
            "Download Contents",
            act::DownloadNow { path: path.clone() },
        ));
        if icloud {
            out.push(MenuEntry::item(
                "Free Up Space in Folder",
                act::FreeUpSpace { path },
            ));
        }
    } else if badge(&path, false, cx) == Some(CloudBadge::OnlineOnly) {
        out.push(MenuEntry::item("Download Now", act::DownloadNow { path }));
    } else if icloud {
        out.push(MenuEntry::item("Free Up Space", act::FreeUpSpace { path }));
    }
    out
}

/// The background menu of a pane showing `folder` (spec 21): "Sync Now
/// with <Provider>" inside a cloud store, when the helper is installed.
pub fn background_entries(folder: &Path, cx: &mut App) -> Vec<MenuEntry> {
    if !helper_available(cx) {
        return Vec::new();
    }
    match sync::provider(folder) {
        Some(provider) => vec![MenuEntry::item(
            format!("Sync Now with {provider}"),
            act::SyncNow {
                path: folder.to_path_buf(),
            },
        )],
        None => Vec::new(),
    }
}

/// Whether Refresh (⌘R) on `folder` should run Sync Now instead of a
/// plain reload (a cloud folder, helper installed). Dispatch
/// `actions::cloud::SyncNow` then.
#[allow(dead_code)] // the Refresh handler checks this
pub fn refresh_syncs(folder: &Path, cx: &mut App) -> bool {
    helper_available(cx) && sync::provider(folder).is_some()
}

fn set_busy(cx: &mut App, paths: &[PathBuf], busy: bool) {
    ensure(cx);
    let state = cx.global_mut::<CloudState>();
    for path in paths {
        if busy {
            state.busy.insert(path.clone());
        } else {
            state.busy.remove(path);
            state.dataless.invalidate(path);
        }
    }
    cx.refresh_windows();
}

fn helper(cx: &mut App) -> Option<PathBuf> {
    ensure(cx);
    cx.global::<CloudState>().helper.clone()
}

/// Register the cloud action handlers on the workspace root
/// (`workspace/actions.rs`).
pub fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(cx.listener(|ws, a: &act::DownloadNow, _, cx| {
            jobs::start(jobs::JobKind::Download, a.path.clone(), ws, cx);
        }))
        .on_action(cx.listener(|ws, a: &act::FreeUpSpace, _, cx| {
            jobs::start(jobs::JobKind::Evict, a.path.clone(), ws, cx);
        }))
        .on_action(cx.listener(|ws, a: &act::SyncNow, _, cx| {
            sync::start(a.path.clone(), ws, cx);
        }))
}
