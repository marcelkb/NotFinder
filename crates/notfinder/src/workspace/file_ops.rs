//! File-operation commands (spec 20, 21, 22): the keyboard and menu-bar
//! actions act on the active pane's selection (else its focused item);
//! context-menu commands carry their targets. Copies and moves are in
//! `file_ops_transfer.rs`, the Trash and deleting in `file_ops_trash.rs`,
//! the context menus in `file_ops_menu.rs`.

use std::path::{Path, PathBuf};

use gpui::{prelude::*, App, AppContext, Context, Div, Stateful, Window};
use nf_core::ops::create::{self, NewKind};
use nf_core::ops::journal::{items, new_label, rename_label};
use nf_core::ops::undo::Direction;
use nf_core::ops::{sys, Mode, Record, Step};

use super::overlays::Placement;
use super::Workspace;
use crate::actions::file_ops::{self as fa, Command, DropFiles, FileCommand, TrashFiles};
use crate::dialogs::batch_rename::BatchRenameDialog;
use crate::ops::{history, messages, run_job};
use crate::pane::TabLocation;

pub(super) fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(cx.listener(|ws, _: &fa::CopyFiles, _, cx| {
            let targets = ws.targets(cx);
            ws.put_on_pasteboard(targets, false, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::CutFiles, _, cx| {
            let targets = ws.targets(cx);
            ws.put_on_pasteboard(targets, true, cx)
        }))
        .on_action(
            cx.listener(|ws, _: &fa::PasteFiles, window, cx| ws.paste(None, false, window, cx)),
        )
        .on_action(cx.listener(|ws, _: &fa::MovePastedFilesHere, window, cx| {
            ws.paste(None, true, window, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::CopyPath, _, cx| {
            let target = ws.focused_target(cx).into_iter().collect();
            ws.copy_paths(target, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::Duplicate, _, cx| {
            let targets = ws.targets(cx);
            ws.duplicate(targets, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::NewFolder, _, cx| ws.create_new(NewKind::Folder, cx)))
        .on_action(cx.listener(|ws, _: &fa::NewFile, _, cx| ws.create_new(NewKind::File, cx)))
        .on_action(cx.listener(|ws, _: &fa::Rename, _, cx| {
            ws.with_active_listing(cx, |l, cx| l.start_rename_focused(cx))
        }))
        .on_action(cx.listener(|ws, _: &fa::BatchRename, window, cx| {
            let targets = ws.targets(cx);
            ws.batch_rename(targets, window, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::MakeAlias, _, cx| {
            if let Some(target) = ws.focused_target(cx) {
                ws.make_alias(target, cx)
            }
        }))
        .on_action(cx.listener(|ws, _: &fa::MakeSymlink, _, cx| {
            let targets = ws.targets(cx);
            ws.make_symlinks(targets, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::Compress, _, cx| {
            let target = ws.focused_target(cx).into_iter().collect();
            ws.compress(target, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::MoveToTrash, window, cx| {
            let targets = ws.targets(cx);
            ws.request_trash(targets, window, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::DeleteImmediately, window, cx| {
            let targets = ws.targets(cx);
            ws.confirm_delete(targets, window, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::EmptyTrash, window, cx| ws.empty_trash(window, cx)))
        .on_action(cx.listener(|ws, action: &TrashFiles, window, cx| {
            ws.trash_dropped(action.paths.clone(), window, cx)
        }))
        .on_action(cx.listener(|ws, _: &fa::Undo, _, cx| ws.undo_redo(Direction::Undo, cx)))
        .on_action(cx.listener(|ws, _: &fa::Redo, _, cx| ws.undo_redo(Direction::Redo, cx)))
        .on_action(cx.listener(|ws, _: &fa::RevealInFinder, _, cx| {
            if let Some(target) = ws.focused_target(cx) {
                reveal(vec![target], cx)
            }
        }))
        .on_action(cx.listener(|ws, _: &fa::Share, window, cx| {
            let targets = ws.targets(cx);
            let at = window.mouse_position();
            share(&targets, (f32::from(at.x), f32::from(at.y)), window)
        }))
        .on_action(cx.listener(|ws, _: &fa::ShowContextMenu, window, cx| {
            let pane = ws.active_pane().clone();
            let item = ws
                .active_listing(cx)
                .and_then(|l| l.read(cx).context_focus());
            let disk_usage = ws.active_tab(cx).read(cx).disk_usage().cloned();
            let duplicates = ws.active_tab(cx).read(cx).duplicates().cloned();
            let size = window.viewport_size();
            let at = window.mouse_position();
            let inside = at.x > gpui::px(0.)
                && at.y > gpui::px(0.)
                && at.x < size.width
                && at.y < size.height;
            let at = if inside {
                at
            } else {
                gpui::point(gpui::px(260.), gpui::px(160.))
            };
            match (disk_usage, duplicates) {
                (Some(view), _) => view.update(cx, |v, cx| v.show_selection_menu(at, cx)),
                (None, Some(view)) => view.update(cx, |v, cx| v.show_selection_menu(at, cx)),
                (None, None) => ws.show_file_menu(&pane, at, item, window, cx),
            }
        }))
        .on_action(cx.listener(|ws, action: &FileCommand, window, cx| {
            ws.run_command(action.clone(), window, cx)
        }))
        .on_action(cx.listener(|ws, action: &DropFiles, window, cx| {
            let force = if action.force_copy {
                Some(Mode::Copy)
            } else if action.force_move {
                Some(Mode::Move)
            } else {
                None
            };
            ws.drop_files(action.paths.clone(), action.dest.clone(), force, window, cx)
        }))
}

/// Locations whose items are files on this Mac: local folders (flat view
/// included), search results, Recents and the Trash.
fn shows_local_items(location: &TabLocation) -> bool {
    location.has_mac_items()
}

fn reveal(paths: Vec<PathBuf>, cx: &mut App) {
    cx.background_executor()
        .spawn(async move { crate::platform::reveal_in_finder(&paths) })
        .detach();
}

fn share(paths: &[PathBuf], at: (f32, f32), window: &Window) {
    if paths.is_empty() {
        return;
    }
    if let Some(view) = crate::ops::ns_view(window) {
        // SAFETY: the window's own content view, on the main thread.
        unsafe {
            crate::platform::open_with::show_share_picker(view, paths, (at.0 as f64, at.1 as f64))
        };
    }
}

fn open_files(paths: Vec<PathBuf>, cx: &mut App) {
    let open = cx.background_executor().spawn(async move {
        paths
            .iter()
            .filter_map(|p| crate::platform::open_path(p).err())
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let errors = open.await;
        if let Some(text) = messages::problems_text(&errors) {
            cx.update(|cx| crate::notices::show_error(cx, text)).ok();
        }
    })
    .detach();
}

impl Workspace {
    pub(super) fn with_active_listing(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut crate::listing::Listing, &mut Context<crate::listing::Listing>),
    ) {
        if let Some(listing) = self.active_listing(cx) {
            listing.update(cx, f);
        }
    }

    /// The active tab's folder, if it is a local folder.
    pub(super) fn active_folder(&self, cx: &App) -> Option<PathBuf> {
        self.active_tab(cx)
            .read(cx)
            .location()
            .local_path()
            .map(Path::to_path_buf)
    }

    /// Where new items and pastes go: the active tab's folder, in Column
    /// view the focused column's folder (spec 12).
    pub(super) fn target_folder(&self, cx: &App) -> Option<PathBuf> {
        self.active_listing(cx)
            .and_then(|l| l.read(cx).target_folder())
            .or_else(|| self.active_folder(cx))
    }

    /// Keyboard targets: the selection of the active pane, else its
    /// focused item, sorted by path (local folders, search results, Recents
    /// and the Trash, whose items are files on this Mac).
    pub(super) fn targets(&self, cx: &App) -> Vec<PathBuf> {
        if let Some(view) = self.active_tab(cx).read(cx).disk_usage() {
            return view.read(cx).selected_paths();
        }
        if let Some(view) = self.active_tab(cx).read(cx).duplicates() {
            return view.read(cx).selected_paths();
        }
        let Some(listing) = self.active_listing(cx) else {
            return Vec::new();
        };
        let listing = listing.read(cx);
        if !shows_local_items(listing.location()) {
            return Vec::new();
        }
        let mut paths: Vec<PathBuf> = listing
            .selected_entries()
            .iter()
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            paths.extend(listing.focused_entry().map(|e| e.path.clone()));
        }
        paths.sort();
        paths
    }

    /// How many duplicate sets of the active duplicates tab `targets` would
    /// leave without a copy, and the set's name when it is one (spec 40
    /// F29). `(0, None)` in any other tab.
    pub(super) fn whole_duplicate_sets(
        &self,
        targets: &[PathBuf],
        cx: &App,
    ) -> (usize, Option<String>) {
        match self.active_tab(cx).read(cx).duplicates() {
            Some(view) => view.read(cx).whole_sets(targets),
            None => (0, None),
        }
    }

    /// The focused item of the active pane (single-item keyboard actions).
    pub(super) fn focused_target(&self, cx: &App) -> Option<PathBuf> {
        if let Some(view) = self.active_tab(cx).read(cx).disk_usage() {
            return view.read(cx).selected_paths().into_iter().next();
        }
        if let Some(view) = self.active_tab(cx).read(cx).duplicates() {
            let view = view.read(cx);
            return view
                .selected_entry()
                .map(|e| e.path)
                .or_else(|| view.selected_paths().into_iter().next());
        }
        let listing = self.active_listing(cx)?;
        let listing = listing.read(cx);
        if !shows_local_items(listing.location()) {
            return None;
        }
        listing
            .focused_entry()
            .or_else(|| listing.selected_entries().first().copied())
            .map(|e| e.path.clone())
    }

    /// In split view: the other pane's folder, when it is a local folder
    /// other than this pane's.
    pub(super) fn other_pane_folder(&self, cx: &App) -> Option<PathBuf> {
        if self.panes.len() < 2 {
            return None;
        }
        let other = (self.active_pane + 1) % self.panes.len();
        let folder = self.panes[other]
            .read(cx)
            .active_tab()
            .read(cx)
            .location()
            .local_path()?
            .to_path_buf();
        (Some(&folder) != self.active_folder(cx).as_ref()).then_some(folder)
    }

    /// Re-list the visible folder of every pane.
    pub(super) fn refresh_panes(&mut self, cx: &mut Context<Self>) {
        for pane in self.panes.clone() {
            if let Some(listing) = pane.read(cx).active_listing(cx) {
                listing.update(cx, |l, cx| l.reload(cx));
            }
        }
    }

    /// Select `placed` in every pane whose folder holds them (F09).
    pub(super) fn select_in_panes(&mut self, placed: &[PathBuf], cx: &mut Context<Self>) {
        for pane in self.panes.clone() {
            let Some(listing) = pane.read(cx).active_listing(cx) else {
                continue;
            };
            let Some(folder) = listing
                .read(cx)
                .location()
                .local_path()
                .map(Path::to_path_buf)
            else {
                continue;
            };
            let names: Vec<String> = placed
                .iter()
                .filter(|p| p.parent() == Some(folder.as_path()))
                .map(|p| nf_core::entry::display_name(p))
                .collect();
            if !names.is_empty() {
                listing.update(cx, |l, cx| l.select_names(names, cx));
            }
        }
    }

    fn put_on_pasteboard(&mut self, targets: Vec<PathBuf>, cut: bool, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        let n = targets.len();
        crate::ops::ops(cx).update(cx, |ops, cx| ops.put_files(targets, cut, cx));
        crate::notices::show(cx, messages::clipboard_notice(cut, n));
    }

    fn copy_paths(&mut self, targets: Vec<PathBuf>, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        let text: Vec<String> = targets.iter().map(|p| p.display().to_string()).collect();
        crate::platform::pasteboard::write_text(&text.join("\n"));
        crate::notices::show(cx, messages::copy_path_notice(targets.len()));
    }

    fn undo_redo(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let ws = cx.entity().downgrade();
        history::step(direction, cx, move |cx| {
            ws.update(cx, |ws, cx| ws.refresh_panes(cx)).ok();
        });
    }

    /// New Folder / New File in the active folder, then rename it.
    fn create_new(&mut self, kind: NewKind, cx: &mut Context<Self>) {
        let location = self.active_tab(cx).read(cx).location().clone();
        if crate::listing::refuse_in_results(&location, cx) {
            return;
        }
        let Some(dir) = self.target_folder(cx) else {
            crate::notices::show(cx, format!("A new {} can't be created here", kind.noun()));
            return;
        };
        self.create_new_in(kind, dir, cx);
    }

    pub(super) fn create_new_in(&mut self, kind: NewKind, dir: PathBuf, cx: &mut Context<Self>) {
        let display = if dir == Path::new("/") {
            crate::sidebar::boot_volume_name(cx)
        } else {
            folder_display(&dir)
        };
        let listing = self.active_listing(cx);
        let task = cx.background_executor().spawn(async move {
            match create::create_new(&dir, kind) {
                Ok(path) => {
                    let name = nf_core::entry::display_name(&path);
                    let record = Record::new(new_label(std::slice::from_ref(&name))).created(&path);
                    Ok((path, record))
                }
                Err(e) => Err(create::explain_failure(
                    kind,
                    &create::folder_facts(&dir, &display),
                    &e,
                )),
            }
        });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| match result {
                Ok((path, record)) => {
                    history::record(cx, record);
                    if let Some(listing) = listing {
                        // In the listing, or in Column view in the column
                        // that lists the folder (it re-lists by itself).
                        listing.update(cx, |l, cx| {
                            l.rename_path_when_listed(path, cx);
                            l.reload(cx);
                        });
                    }
                }
                // F03: a notice saying what, where and why.
                Err(text) => crate::notices::show(cx, text),
            })
            .ok();
        })
        .detach();
    }

    fn batch_rename(&mut self, targets: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if targets.len() < 2 {
            self.with_active_listing(cx, |l, cx| l.start_rename_focused(cx));
            return;
        }
        let Some(listing) = self.active_listing(cx) else {
            return;
        };
        // In listing order, with the folder's other names.
        let (items, others) = {
            let l = listing.read(cx);
            let items: Vec<(PathBuf, bool)> = l
                .selected_entries()
                .iter()
                .map(|e| (e.path.clone(), e.is_dir && !e.is_package))
                .collect();
            let chosen: Vec<String> = items
                .iter()
                .map(|(p, _)| nf_core::entry::display_name(p))
                .collect();
            let others: Vec<String> = l
                .all_names()
                .into_iter()
                .filter(|n| !chosen.contains(n))
                .collect();
            (items, others)
        };
        if items.len() < 2 {
            return;
        }
        let ws = cx.entity().downgrade();
        let dialog = cx.new(|cx| {
            BatchRenameDialog::new(
                items,
                others,
                move |renames, cx| {
                    ws.update(cx, |ws, cx| ws.apply_renames(renames, cx)).ok();
                },
                window,
                cx,
            )
        });
        self.show_overlay(dialog, Placement::Modal, window, cx);
    }

    fn apply_renames(&mut self, renames: Vec<(PathBuf, String)>, cx: &mut Context<Self>) {
        let names: Vec<String> = renames.iter().map(|(_, n)| n.clone()).collect();
        let ws = cx.entity().downgrade();
        run_job(
            cx,
            format!("Renaming {}", items(renames.len())),
            move |_, _| nf_core::ops::rename::rename_batch(&renames),
            move |outcome, cx| {
                let mut record = Record::new(rename_label(&names));
                let placed: Vec<PathBuf> =
                    outcome.renamed.iter().map(|(_, to)| to.clone()).collect();
                for (from, to) in outcome.renamed {
                    record.steps.push(Step::Renamed { from, to });
                }
                let done = record.steps.len();
                history::record(cx, record);
                match messages::problems_text(&outcome.failures) {
                    Some(text) => crate::notices::show_error(cx, text),
                    None => crate::notices::show(cx, format!("Renamed {}", items(done))),
                }
                ws.update(cx, |ws, cx| {
                    ws.select_in_panes(&placed, cx);
                    ws.refresh_panes(cx);
                })
                .ok();
            },
        );
    }

    /// A context-menu command with its own targets.
    fn run_command(&mut self, action: FileCommand, window: &mut Window, cx: &mut Context<Self>) {
        let targets = action.targets;
        match action.command {
            Command::Open => self.open_targets(targets, window, cx),
            Command::OpenWith(app) => {
                cx.background_executor()
                    .spawn(async move { crate::platform::open_with::open_with(&targets, &app) })
                    .detach();
            }
            Command::Copy => self.put_on_pasteboard(targets, false, cx),
            Command::Cut => self.put_on_pasteboard(targets, true, cx),
            Command::CopyPath => self.copy_paths(targets, cx),
            Command::PasteInto(folder) => self.paste(Some(folder), false, window, cx),
            Command::Rename => {
                if let Some(path) = targets.first().cloned() {
                    self.with_active_listing(cx, |l, cx| l.start_rename_path(&path, cx));
                }
            }
            Command::Duplicate => self.duplicate(targets, cx),
            Command::MakeAlias => {
                if let Some(target) = targets.into_iter().next() {
                    self.make_alias(target, cx)
                }
            }
            Command::MakeSymlinks => self.make_symlinks(targets, cx),
            Command::Compress => self.compress(targets, cx),
            Command::ExtractHere => {
                if let Some(target) = targets.into_iter().next() {
                    self.extract(target, cx)
                }
            }
            Command::Share => {
                let at = action.anchor.unwrap_or_else(|| {
                    (
                        f32::from(window.mouse_position().x),
                        f32::from(window.mouse_position().y),
                    )
                });
                share(&targets, at, window)
            }
            Command::BatchRename => self.batch_rename(targets, window, cx),
            Command::CopyToOtherPane | Command::MoveToOtherPane => {
                let mode = if action.command == Command::CopyToOtherPane {
                    Mode::Copy
                } else {
                    Mode::Move
                };
                if let Some(folder) = self.other_pane_folder(cx) {
                    self.transfer_into(vec![(mode, targets)], folder, window, cx);
                }
            }
            Command::RevealInFinder => reveal(targets, cx),
            Command::Tag(label) => {
                let ws = cx.entity().downgrade();
                let task = cx.background_executor().spawn(async move {
                    targets
                        .iter()
                        .filter_map(|p| {
                            crate::platform::files::set_label(p, label)
                                .err()
                                .map(|e| sys::reason_at(&e, p))
                        })
                        .collect::<Vec<_>>()
                });
                cx.spawn(async move |_, cx| {
                    let errors = task.await;
                    cx.update(|cx| {
                        if let Some(first) = errors.first() {
                            crate::notices::show_error(
                                cx,
                                format!("Couldn't change the tag: {first}"),
                            );
                        }
                        ws.update(cx, |ws, cx| ws.refresh_panes(cx)).ok();
                    })
                    .ok();
                })
                .detach();
            }
            Command::MoveToTrash => self.request_trash(targets, window, cx),
            Command::DeleteImmediately => self.confirm_delete(targets, window, cx),
            Command::NewFolder | Command::NewFile => {
                let kind = if action.command == Command::NewFolder {
                    NewKind::Folder
                } else {
                    NewKind::File
                };
                match self.target_folder(cx) {
                    Some(dir) => self.create_new_in(kind, dir, cx),
                    None => self.create_new(kind, cx),
                }
            }
            Command::QuickLook => crate::preview::quicklook::show_paths(&targets, window),
            Command::GetInfo => {
                if let Some(path) = targets.first() {
                    crate::dialogs::get_info::open_path(self, path, window, cx)
                }
            }
        }
    }

    /// Open from the context menu: one folder navigates; otherwise files
    /// open in their apps and folders open as new tabs (spec 22).
    fn open_targets(&mut self, targets: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let is_folder = |p: &PathBuf| {
            p.is_dir()
                && !nf_core::kind::is_package_extension(
                    &nf_core::entry::extension_of(&folder_display(p)).unwrap_or_default(),
                )
        };
        if let [only] = targets.as_slice() {
            if is_folder(only) {
                let location = TabLocation::Local(only.clone());
                self.active_tab(cx)
                    .update(cx, |tab, cx| tab.navigate(location, None, cx));
                return;
            }
        }
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) =
            targets.into_iter().partition(is_folder);
        if !files.is_empty() {
            open_files(files, cx);
        }
        let pane = self.active_pane().clone();
        for folder in folders {
            pane.update(cx, |pane, cx| {
                let index = pane.tab_count();
                pane.insert_tab(index, TabLocation::Local(folder), window, cx)
            });
        }
    }
}

fn folder_display(path: &Path) -> String {
    nf_core::entry::display_name(path)
}
