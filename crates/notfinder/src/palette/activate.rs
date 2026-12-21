//! What Enter, clicks, ⌘↩, ⇧↩ and the ⌘K actions do (spec 30 §9, spec 40
//! F18/F19). Every activation closes the palette first and records the
//! query in the history.

use std::path::{Path, PathBuf};

use gpui::{ClipboardItem, Context, Window};

use super::rows::{Command, RowAction, RowKind};
use super::Palette;
use crate::pane::location::SearchQuery;
use crate::pane::TabLocation;
use crate::workspace::Workspace;

impl Palette {
    /// Enter: run the ⌘K panel's highlighted action, or activate the row.
    pub(super) fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.actions_open {
            let action = self
                .selected_row()
                .and_then(|r| r.actions().get(self.action_ix).copied());
            if let Some(action) = action {
                self.run_action(action, window, cx);
            }
        } else {
            self.activate(self.selected, window, cx);
        }
    }

    /// Activate row `ix` (Enter or a click).
    pub(super) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else {
            return;
        };
        self.selected = ix;
        match (&row.kind, row.path) {
            (RowKind::Folder, Some(path)) => self.close_then(window, cx, move |ws, window, cx| {
                go_to(ws, TabLocation::Local(path), None, window, cx)
            }),
            (RowKind::File, Some(path)) => self.close_then(window, cx, move |ws, window, cx| {
                open_file(ws, path, window, cx)
            }),
            (RowKind::Command(Command::CopyCurrentDirectory), _) => {
                if let Some(folder) = self.current_folder.clone() {
                    copy_path(&folder, cx);
                }
                self.close_then(window, cx, |_, _, _| {});
            }
            (RowKind::Command(Command::Settings), _) => {
                self.close_then(window, cx, |_, window, cx| {
                    window.dispatch_action(Box::new(crate::actions::app::OpenSettings), cx)
                })
            }
            (RowKind::Command(Command::DiskUsage), _) => {
                self.close_then(window, cx, |_, window, cx| {
                    window.dispatch_action(Box::new(crate::actions::navigation::GoDiskUsage), cx)
                })
            }
            (RowKind::Command(Command::Trash), _) => {
                self.close_then(window, cx, |_, window, cx| {
                    window.dispatch_action(Box::new(crate::actions::navigation::GoTrash), cx)
                })
            }
            (RowKind::Command(Command::FindFiles), _) => {
                self.close_then(window, cx, |_, window, cx| {
                    window.dispatch_action(Box::new(crate::actions::search::FindFiles), cx)
                })
            }
            (RowKind::Command(Command::Duplicates), _) => {
                self.close_then(window, cx, |_, window, cx| {
                    window.dispatch_action(Box::new(crate::actions::navigation::GoDuplicates), cx)
                })
            }
            _ => {}
        }
    }

    pub(super) fn run_action(
        &mut self,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        let Some(path) = row.path.clone() else {
            return;
        };
        let is_folder = row.kind == RowKind::Folder;
        match action {
            RowAction::Open => self.activate(self.selected, window, cx),
            RowAction::ShowInFolder => self.close_then(window, cx, move |ws, window, cx| {
                reveal_in_parent(ws, &path, false, window, cx)
            }),
            RowAction::OpenInNewTab => self.close_then(window, cx, move |ws, window, cx| {
                if is_folder {
                    open_tab(ws, TabLocation::Local(path), None, window, cx)
                } else {
                    reveal_in_parent(ws, &path, true, window, cx)
                }
            }),
            RowAction::RevealInFinder => self.close_then(window, cx, move |_, _, cx| {
                cx.background_executor()
                    .spawn(async move { crate::platform::reveal_in_finder(&[path]) })
                    .detach();
            }),
            RowAction::CopyPath => {
                copy_path(&path, cx);
                self.close_then(window, cx, |_, _, _| {});
            }
        }
    }

    /// ⌘↩: a file is shown selected in its folder; folders and commands
    /// act as with ↩ (spec 40 F18).
    pub(super) fn show_in_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.actions_open {
            return;
        }
        match self.selected_row().cloned() {
            Some(row) if row.is_file() => {
                let path = row.path.unwrap_or_default();
                self.close_then(window, cx, move |ws, window, cx| {
                    reveal_in_parent(ws, &path, false, window, cx)
                });
            }
            Some(_) => self.activate(self.selected, window, cx),
            None => {}
        }
    }

    /// ⇧↩: every hit in a new "Search: q" tab (spec 40 F19).
    pub(super) fn all_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.trim().to_string();
        if query.is_empty() || self.is_path_query() {
            return;
        }
        self.close_then(window, cx, move |ws, window, cx| {
            let location = TabLocation::SearchResults(SearchQuery {
                text: query,
                scope: None,
                find: None,
            });
            open_tab(ws, location, None, window, cx);
        });
    }

    /// Close the palette, record the query, then act on the workspace.
    fn close_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        super::history::record(&self.query, cx);
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        workspace.update(cx, |ws, cx| {
            ws.dismiss_overlay(window, cx);
            then(ws, window, cx);
        });
    }
}

fn copy_path(path: &Path, cx: &mut gpui::App) {
    cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
    // The same words as the path bar's Copy Path.
    crate::status_bar::flash(cx, "Path copied", crate::status_bar::FLASH_DURATION);
}

/// Whether the active tab is a results tab (never reused for revealing).
fn active_is_results(ws: &Workspace, cx: &gpui::App) -> bool {
    matches!(
        ws.active_tab(cx).read(cx).location(),
        TabLocation::SearchResults(_)
    )
}

/// Navigate the active tab (a results tab is kept: a new tab opens).
pub fn go_to(
    ws: &mut Workspace,
    location: TabLocation,
    reveal: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if active_is_results(ws, cx) {
        open_tab(ws, location, reveal, window, cx);
        return;
    }
    ws.active_tab(cx)
        .update(cx, |tab, cx| tab.navigate(location, reveal, cx));
    ws.active_pane().read(cx).focus_active(window, cx);
}

/// A new tab after the active one, optionally revealing an item.
pub fn open_tab(
    ws: &mut Workspace,
    location: TabLocation,
    reveal: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = ws.active_pane().clone();
    pane.update(cx, |pane, cx| {
        let index = pane.active_index() + 1;
        pane.insert_tab(index, location, window, cx);
        if let (Some(name), Some(listing)) = (reveal, pane.active_listing(cx)) {
            listing.update(cx, |l, cx| l.reveal(name, cx));
        }
    });
}

/// Show `path` selected in its folder, in the active tab or a new one.
fn reveal_in_parent(
    ws: &mut Workspace,
    path: &Path,
    new_tab: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let location = TabLocation::Local(parent.to_path_buf());
    let name = Some(name.to_string_lossy().into_owned());
    if new_tab {
        open_tab(ws, location, name, window, cx);
    } else {
        go_to(ws, location, name, window, cx);
    }
}

/// Open a file (or an app, any package: spec 40 F23) with its default app;
/// a symlink that leads to a folder is navigated into instead (the index
/// doesn't follow links).
fn open_file(ws: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let check = path.clone();
    let probe = cx.background_executor().spawn(async move {
        matches!(
            nf_core::package::go_target(&check),
            nf_core::package::GoTarget::Folder(_)
        )
    });
    let is_dir = cx
        .background_executor()
        .block_with_timeout(std::time::Duration::from_millis(20), probe)
        .unwrap_or(false);
    if is_dir {
        go_to(ws, TabLocation::Local(path), None, window, cx);
        return;
    }
    let open = cx
        .background_executor()
        .spawn(async move { crate::platform::open_path(&path) });
    cx.spawn(async move |_, cx| {
        if let Err(e) = open.await {
            cx.update(|cx| crate::notices::show_error(cx, e.to_string()))
                .ok();
        }
    })
    .detach();
}
