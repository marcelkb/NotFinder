//! Script actions (docs/specs/26-scripts-and-image-tools.md): the user's
//! own executable scripts in the Scripts folder
//! (`<support folder>/actions/`), offered in the item menu for matching
//! items and run on the menu's targets in the background.
//!
//! * The folder is scanned off the UI thread at startup, while the feature
//!   is on whenever the folder changes (FSEvents), on Reload, and each time
//!   an item menu asks for its entries; the menu uses the latest scan.
//! * For the item menu: [`menu_entries`] (spec 21 group 2). For Settings ›
//!   General › Script Actions: [`enabled`], [`set_enabled`],
//!   [`folder_status`], [`open_folder`], [`reload`].
//! * Commands: `actions::scripts` (RunScript from the menu; Open Scripts
//!   Folder, Reload Scripts, Stop Scripts and Toggle Script Actions for the
//!   palette).
//!
//! Files: `header.rs` (the `@notfinder.*` header), `filter.rs` (type
//! filters), `discover.rs` (scanning), `seed.rs` (README and examples),
//! `process.rs` (running with a time limit and cancellation), `run.rs`
//! (running a chosen script and reporting the outcome).

mod discover;
mod filter;
mod header;
pub mod process;
mod run;
mod seed;
#[cfg(test)]
pub mod testdir;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use gpui::{prelude::*, App, Context, Div, Global, Stateful, Task};

use crate::actions::scripts as act;
use crate::prefs::{self, PrefsGlobal};
use crate::ui::{MenuEntry, MenuItem};
use crate::workspace::Workspace;
use discover::Scan;
use filter::Item;

/// Changes in the folder within this window are scanned once.
const WATCH_BATCH: Duration = Duration::from_millis(250);

/// The Scripts folder.
pub fn folder() -> PathBuf {
    crate::paths::support_dir().join("actions")
}

#[derive(Default)]
struct ScriptsState {
    /// The latest scan of the folder.
    scan: Scan,
    /// A scan has finished since startup.
    scanned: bool,
    /// Only the newest scan is kept.
    generation: u64,
    /// Watches the folder while the feature is on.
    watch: Option<Task<()>>,
    running: Vec<Running>,
    next_run: u64,
}

impl Global for ScriptsState {}

struct Running {
    id: u64,
    name: String,
    cancel: Arc<AtomicBool>,
    /// The "Running …" notice was shown.
    announced: bool,
}

/// Set up the state, the app-level commands and the first scan.
pub fn init(cx: &mut App) {
    cx.set_global(ScriptsState::default());
    cx.on_action(|_: &act::OpenScriptsFolder, cx| open_folder(cx));
    cx.on_action(|_: &act::ReloadScripts, cx| reload(cx));
    cx.on_action(|_: &act::StopScripts, cx| {
        stop_all(cx);
    });
    cx.on_action(|_: &act::ToggleScriptActions, cx| {
        let on = !enabled(cx);
        set_enabled(on, cx);
        crate::notices::show(
            cx,
            if on {
                "Script actions are on"
            } else {
                "Script actions are off"
            },
        );
    });
    let mut was_enabled = enabled(cx);
    cx.observe_global::<PrefsGlobal>(move |cx| {
        let now = enabled(cx);
        if now != was_enabled {
            was_enabled = now;
            apply_enabled(now, cx);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let stopping = stop_all(cx);
        let timer = cx.background_executor().timer(Duration::from_millis(100));
        async move {
            if stopping {
                timer.await;
            }
        }
    })
    .detach();
    apply_enabled(enabled(cx), cx);
}

/// "Run script actions".
pub fn enabled(cx: &App) -> bool {
    prefs::prefs(cx).scripts.enabled
}

/// Turn script actions on (creating and seeding the folder if needed) or
/// off.
pub fn set_enabled(on: bool, cx: &mut App) {
    prefs::update(cx, |p| p.scripts.enabled = on);
}

fn apply_enabled(on: bool, cx: &mut App) {
    if !on {
        if cx.has_global::<ScriptsState>() {
            cx.global_mut::<ScriptsState>().watch = None;
        }
        rescan(cx);
        return;
    }
    let dir = folder();
    let create = cx
        .background_executor()
        .spawn(async move { seed::ensure_folder(&dir) });
    cx.spawn(async move |cx| {
        if let Err(e) = create.await {
            log::warn!("can't create the Scripts folder: {e}");
        }
        cx.update(|cx| {
            watch(cx);
            rescan(cx);
        })
        .ok();
    })
    .detach();
}

/// Scan the folder in the background and keep the result.
fn rescan(cx: &mut App) {
    if !cx.has_global::<ScriptsState>() {
        return;
    }
    let state = cx.global_mut::<ScriptsState>();
    state.generation += 1;
    let generation = state.generation;
    let dir = folder();
    let scan = cx
        .background_executor()
        .spawn(async move { discover::scan(&dir) });
    cx.spawn(async move |cx| {
        let scan = scan.await;
        cx.update(|cx| {
            let state = cx.global_mut::<ScriptsState>();
            if state.generation != generation {
                return;
            }
            let changed = !state.scanned || state.scan != scan;
            state.scan = scan;
            state.scanned = true;
            if changed {
                log::debug!("scripts: {} found", state.scan.scripts.len());
                cx.refresh_windows();
            }
        })
        .ok();
    })
    .detach();
}

/// Watch the folder (FSEvents) and rescan when it changes; while the
/// feature is on.
fn watch(cx: &mut App) {
    if !enabled(cx) || !cx.has_global::<ScriptsState>() {
        return;
    }
    let dir = folder();
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
    let create = cx.background_executor().spawn(async move {
        nf_core::watch::FolderWatch::new(&dir, move || {
            let _ = tx.unbounded_send(());
        })
    });
    let task = cx.spawn(async move |cx| {
        let _watcher = create.await;
        while rx.next().await.is_some() {
            cx.background_executor().timer(WATCH_BATCH).await;
            while rx.try_recv().is_ok() {}
            if cx.update(rescan).is_err() {
                break;
            }
        }
    });
    cx.global_mut::<ScriptsState>().watch = Some(task);
}

/// Settings › Reload: look at the folder again (and watch it anew).
pub fn reload(cx: &mut App) {
    watch(cx);
    rescan(cx);
}

/// Open Scripts Folder: create (and seed) it if needed, then show it in a
/// new tab of the main window with the README selected (spec 26).
pub fn open_folder(cx: &mut App) {
    let dir = folder();
    let seeding = {
        let dir = dir.clone();
        cx.background_executor()
            .spawn(async move { seed::ensure_folder(&dir) })
    };
    cx.spawn(async move |cx| {
        let result = seeding.await;
        cx.update(|cx| {
            match result {
                Ok(_) => show_in_tab(dir, cx),
                Err(e) => crate::notices::show_error(
                    cx,
                    format!("Couldn't create the Scripts folder: {e}"),
                ),
            }
            reload(cx);
        })
        .ok();
    })
    .detach();
}

/// Open `dir` in a new tab of the active main window (else any), bringing
/// it to the front; without a main window, reveal it in Finder.
fn show_in_tab(dir: PathBuf, cx: &mut App) {
    let readme = dir
        .join(seed::README_NAME)
        .is_file()
        .then(|| seed::README_NAME.to_string());
    let main = cx
        .active_window()
        .and_then(|w| w.downcast::<Workspace>())
        .or_else(|| {
            cx.windows()
                .into_iter()
                .find_map(|w| w.downcast::<Workspace>())
        });
    let location = crate::pane::TabLocation::Local(dir.clone());
    let opened = main.is_some_and(|handle| {
        handle
            .update(cx, |ws, window, cx| {
                window.activate_window();
                ws.open_in_new_tab(location, readme, window, cx);
            })
            .is_ok()
    });
    if opened {
        cx.activate(true);
    } else {
        cx.background_executor()
            .spawn(async move { crate::platform::reveal_in_finder(&[dir]) })
            .detach();
    }
}

/// The Settings row's description: how many scripts were found.
pub fn folder_status(cx: &App) -> String {
    let Some(state) = cx.try_global::<ScriptsState>().filter(|s| s.scanned) else {
        return "Looking for scripts…".into();
    };
    if let Some(error) = &state.scan.error {
        return format!("The Scripts folder can't be read: {error}");
    }
    if !state.scan.exists {
        return "No Scripts folder yet. Turning script actions on or opening the folder \
                creates it with a README and two examples."
            .into();
    }
    let n = state.scan.scripts.len();
    let count = nf_core::format::format_count(n, "script", "scripts");
    format!("{count} loaded — the README there explains the format.")
}

/// The item menu's script entries (spec 21 group 2): when script actions
/// are on, every script whose type filter matches the right-clicked item
/// (`clicked`, `clicked_is_dir`), by name, at most 12. Each runs on all
/// `targets` with `folder` (the pane's folder) as working directory. While
/// scripts run, a "Stop …" entry follows. Uses the latest scan and starts
/// a new one in the background.
#[allow(dead_code)] // the item menu (context-menu area) adds these
pub fn menu_entries(
    clicked: &Path,
    clicked_is_dir: bool,
    targets: &[PathBuf],
    folder: &Path,
    cx: &mut App,
) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    if enabled(cx) {
        rescan(cx);
        let name = nf_core::entry::display_name(clicked);
        let item = Item {
            name: &name,
            is_dir: clicked_is_dir,
        };
        let state = cx.global::<ScriptsState>();
        for script in discover::matching(&state.scan.scripts, &item) {
            entries.push(MenuEntry::item(
                script.name.clone(),
                act::RunScript {
                    script: script.path.clone(),
                    name: script.name.clone(),
                    paths: targets.to_vec(),
                    folder: folder.to_path_buf(),
                },
            ));
        }
    }
    entries.extend(stop_entry(cx));
    entries
}

/// "Stop “Name”" / "Stop N Scripts" while scripts run.
fn stop_entry(cx: &App) -> Option<MenuEntry> {
    let running = &cx.try_global::<ScriptsState>()?.running;
    let label = match running.as_slice() {
        [] => return None,
        [one] => format!("Stop “{}”", one.name),
        more => format!("Stop {} Scripts", more.len()),
    };
    Some(MenuItem::new(label, act::StopScripts).into())
}

fn add_running(name: &str, cx: &mut App) -> (u64, Arc<AtomicBool>) {
    let state = cx.global_mut::<ScriptsState>();
    state.next_run += 1;
    let cancel = Arc::new(AtomicBool::new(false));
    state.running.push(Running {
        id: state.next_run,
        name: name.to_string(),
        cancel: cancel.clone(),
        announced: false,
    });
    (state.next_run, cancel)
}

fn is_running(id: u64, cx: &App) -> bool {
    cx.try_global::<ScriptsState>()
        .is_some_and(|s| s.running.iter().any(|r| r.id == id))
}

fn mark_announced(id: u64, cx: &mut App) {
    if let Some(run) = cx
        .global_mut::<ScriptsState>()
        .running
        .iter_mut()
        .find(|r| r.id == id)
    {
        run.announced = true;
    }
}

/// Forget a finished run; whether its "Running …" notice was shown.
fn remove_running(id: u64, cx: &mut App) -> bool {
    let running = &mut cx.global_mut::<ScriptsState>().running;
    let announced = running
        .iter()
        .find(|r| r.id == id)
        .is_some_and(|r| r.announced);
    running.retain(|r| r.id != id);
    announced
}

/// Ask every running script to stop. Whether any was running.
fn stop_all(cx: &mut App) -> bool {
    let Some(state) = cx.try_global::<ScriptsState>() else {
        return false;
    };
    for run in &state.running {
        run.cancel.store(true, Ordering::Relaxed);
    }
    !state.running.is_empty()
}

/// Register the handlers that need the workspace (`workspace/actions.rs`).
pub fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element.on_action(cx.listener(|ws, a: &act::RunScript, _, cx| run::start(a, ws, cx)))
}
