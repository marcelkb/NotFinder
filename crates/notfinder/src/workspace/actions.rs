//! Workspace-wide command handlers. Commands act on the active pane's
//! active tab, whichever element has focus (spec 10 "Menu commands act on
//! the active pane").
//!
//! An area that adds commands writes a `register(div, cx)` function next
//! to its code and calls it from [`register`] (one line).

use gpui::{prelude::*, Context, Div, Stateful, Window};
use nf_core::places::StandardPlace;
use nf_core::{SortKey, SortSpec};

use super::Workspace;
use crate::actions::{app, navigation as nav, selection as sel, tabs, view};
use crate::listing::{Listing, ViewMode};
use crate::pane::tab::Tab;
use crate::pane::TabLocation;

pub(super) fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let element = register_tabs(element, cx);
    let element = register_navigation(element, cx);
    let element = register_view(element, cx);
    let element = crate::settings::shortcuts::register(element, cx);
    let element = super::chrome::register(element, cx);
    let element = super::menu_bar::register(element, cx);
    let element = crate::sidebar::actions::register(element, cx);
    let element = crate::cloud::register(element, cx);
    let element = crate::remote::register(element, cx);
    let element = crate::preview::actions::register(element, cx);
    let element = crate::listing::view_actions::register(element, cx);
    let element = super::file_ops::register(element, cx);
    let element = crate::search::register(element, cx);
    let element = crate::scripts::register(element, cx);
    let element = crate::image_tools::register(element, cx);
    register_window(element, cx)
}

impl Workspace {
    fn with_tab(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Tab, &mut Context<Tab>)) {
        self.active_tab(cx).update(cx, f);
    }

    fn with_listing(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Listing, &mut Context<Listing>),
    ) {
        if let Some(listing) = self.active_listing(cx) {
            listing.update(cx, f);
        }
    }

    pub(super) fn go_to(
        &mut self,
        location: TabLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_tab(cx, |tab, cx| tab.navigate(location, None, cx));
        self.active_pane().read(cx).focus_active(window, cx);
    }

    fn go_to_place(&mut self, place: StandardPlace, window: &mut Window, cx: &mut Context<Self>) {
        // A place the platform doesn't have is never offered; nothing to do.
        if let Some(path) = place.path() {
            self.go_to(TabLocation::local(path), window, cx);
        }
    }

    fn show_go_to_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::go_to_folder::{GoToFolder, GoToFolderEvent};
        // The path editor in the path bar (spec 14); the dialog elsewhere.
        if self.edit_path_inline(window, cx) {
            return;
        }
        let current = self
            .active_tab(cx)
            .read(cx)
            .location()
            .local_path()
            .map(|p| p.to_path_buf());
        let dialog = cx.new(|cx| GoToFolder::new(current, window, cx));
        let subscription = cx.subscribe_in(
            &dialog,
            window,
            |ws, _, event: &GoToFolderEvent, window, cx| {
                let GoToFolderEvent::Go(path, reveal) = event;
                let location = TabLocation::Local(path.clone());
                let reveal = reveal.clone();
                ws.with_tab(cx, |tab, cx| tab.navigate(location, reveal, cx));
                ws.active_pane().read(cx).focus_active(window, cx);
            },
        );
        self._subscriptions.push(subscription);
        self.show_overlay(dialog, super::overlays::Placement::Top, window, cx);
    }

    pub(crate) fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.with_listing(cx, |l, cx| {
            let sort = l.sort().clicked(key);
            l.set_sort(sort, cx);
        });
    }
}

fn register_tabs(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(cx.listener(|ws, _: &tabs::NewTab, window, cx| {
            ws.active_pane()
                .clone()
                .update(cx, |pane, cx| pane.new_tab(window, cx));
        }))
        .on_action(cx.listener(|ws, _: &tabs::CloseTab, window, cx| {
            // A split pane's last tab closes the pane; the last tab of the
            // only pane is never closed (spec 11).
            let index = ws.active_pane().read(cx).active_index();
            ws.close_tab_at(ws.active_pane, index, window, cx);
        }))
        .on_action(cx.listener(|ws, _: &tabs::NextTab, window, cx| {
            ws.active_pane()
                .clone()
                .update(cx, |pane, cx| pane.cycle(1, window, cx));
        }))
        .on_action(cx.listener(|ws, _: &tabs::PreviousTab, window, cx| {
            ws.active_pane()
                .clone()
                .update(cx, |pane, cx| pane.cycle(-1, window, cx));
        }))
        .on_action(cx.listener(|ws, action: &tabs::ActivateTab, window, cx| {
            ws.active_pane()
                .clone()
                .update(cx, |pane, cx| pane.activate(action.index, window, cx));
        }))
        .on_action(cx.listener(|ws, _: &tabs::OpenFolderInNewTab, _, cx| {
            ws.with_listing(cx, |l, cx| l.open_focused_in_new_tab(cx));
        }))
        .on_action(cx.listener(|ws, action: &tabs::OpenInNewTab, window, cx| {
            let location = TabLocation::Local(action.path.clone());
            ws.open_in_new_tab(location, action.reveal.clone(), window, cx);
        }))
        .on_action(
            cx.listener(|ws, _: &tabs::OpenRecentsInNewTab, window, cx| {
                ws.open_in_new_tab(TabLocation::Recents, None, window, cx);
            }),
        )
        .on_action(cx.listener(|ws, _: &tabs::OpenTrashInNewTab, window, cx| {
            ws.open_in_new_tab(TabLocation::Trash, None, window, cx);
        }))
        .on_action(
            cx.listener(|ws, _: &tabs::OpenDiskUsageInNewTab, window, cx| {
                let location = TabLocation::disk_usage(nf_core::places::home_dir());
                ws.open_in_new_tab(location, None, window, cx);
            }),
        )
        .on_action(cx.listener(|ws, _: &tabs::SwitchPane, window, cx| {
            if ws.panes.len() > 1 {
                let next = (ws.active_pane + 1) % ws.panes.len();
                ws.activate_pane(next, window, cx);
                ws.active_pane().read(cx).focus_active(window, cx);
            }
        }))
}

fn register_navigation(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(
            cx.listener(|ws, _: &nav::Open, _, cx| ws.with_listing(cx, |l, cx| l.open_focused(cx))),
        )
        .on_action(
            cx.listener(|ws, _: &nav::GoToParent, _, cx| {
                ws.with_tab(cx, |t, cx| t.go_to_parent(cx))
            }),
        )
        .on_action(cx.listener(|ws, _: &nav::GoBack, _, cx| ws.with_tab(cx, |t, cx| t.go_back(cx))))
        .on_action(
            cx.listener(|ws, _: &nav::GoForward, _, cx| ws.with_tab(cx, |t, cx| t.go_forward(cx))),
        )
        .on_action(
            cx.listener(|ws, _: &nav::Refresh, _, cx| ws.with_tab(cx, |t, cx| t.refresh(cx))),
        )
        .on_action(
            cx.listener(|ws, _: &nav::GoHome, w, cx| ws.go_to_place(StandardPlace::Home, w, cx)),
        )
        .on_action(cx.listener(|ws, _: &nav::GoDesktop, w, cx| {
            ws.go_to_place(StandardPlace::Desktop, w, cx)
        }))
        .on_action(cx.listener(|ws, _: &nav::GoDownloads, w, cx| {
            ws.go_to_place(StandardPlace::Downloads, w, cx)
        }))
        .on_action(cx.listener(|ws, _: &nav::GoDocuments, w, cx| {
            ws.go_to_place(StandardPlace::Documents, w, cx)
        }))
        .on_action(cx.listener(|ws, _: &nav::GoApplications, w, cx| {
            ws.go_to_place(StandardPlace::Applications, w, cx)
        }))
        .on_action(
            cx.listener(|ws, _: &nav::GoComputer, w, cx| ws.go_to(TabLocation::local("/"), w, cx)),
        )
        .on_action(
            cx.listener(|ws, _: &nav::GoRecents, w, cx| ws.go_to(TabLocation::Recents, w, cx)),
        )
        .on_action(cx.listener(|ws, _: &nav::GoTrash, w, cx| ws.go_to(TabLocation::Trash, w, cx)))
        .on_action(cx.listener(|ws, _: &nav::GoDiskUsage, w, cx| {
            ws.go_to(TabLocation::disk_usage(nf_core::places::home_dir()), w, cx)
        }))
        .on_action(cx.listener(
            |ws, action: &crate::actions::disk_usage::ShowDiskUsage, w, cx| {
                ws.go_to(TabLocation::disk_usage(action.path.clone()), w, cx)
            },
        ))
        .on_action(cx.listener(|ws, _: &nav::GoDuplicates, w, cx| {
            ws.go_to(TabLocation::duplicates(nf_core::places::home_dir()), w, cx)
        }))
        .on_action(cx.listener(
            |ws, action: &crate::actions::duplicates::FindDuplicates, w, cx| {
                ws.go_to(TabLocation::duplicates(action.path.clone()), w, cx)
            },
        ))
        .on_action(
            cx.listener(|ws, _: &nav::GoToFolder, window, cx| ws.show_go_to_folder(window, cx)),
        )
        .on_action(cx.listener(|ws, _: &sel::SelectAll, _, cx| {
            ws.with_listing(cx, |l, cx| l.select_all(cx))
        }))
}

fn register_view(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let set_mode = |mode: ViewMode| {
        move |ws: &mut Workspace, cx: &mut Context<Workspace>| {
            ws.with_listing(cx, |l, cx| l.set_view_mode(mode, cx))
        }
    };
    let list = set_mode(ViewMode::List);
    let icons = set_mode(ViewMode::Icons);
    let columns = set_mode(ViewMode::Columns);
    let gallery = set_mode(ViewMode::Gallery);
    element
        .on_action(cx.listener(move |ws, _: &view::ViewAsList, _, cx| list(ws, cx)))
        .on_action(cx.listener(move |ws, _: &view::ViewAsIcons, _, cx| icons(ws, cx)))
        .on_action(cx.listener(move |ws, _: &view::ViewAsColumns, _, cx| columns(ws, cx)))
        .on_action(cx.listener(move |ws, _: &view::ViewAsGallery, _, cx| gallery(ws, cx)))
        .on_action(cx.listener(|_, _: &view::ToggleHiddenFiles, _, cx| {
            crate::prefs::update(cx, |p| {
                p.listing.show_hidden_files = !p.listing.show_hidden_files
            });
            let shown = crate::prefs::prefs(cx).listing.show_hidden_files;
            crate::notices::show(
                cx,
                if shown {
                    "Showing hidden files"
                } else {
                    "Hiding hidden files"
                },
            );
        }))
        .on_action(cx.listener(|_, _: &view::ToggleFoldersFirst, _, cx| {
            crate::prefs::update(cx, |p| p.listing.folders_first = !p.listing.folders_first);
        }))
        .on_action(cx.listener(|ws, _: &view::ToggleSidebar, _, cx| {
            ws.sidebar.update(cx, |s, cx| s.toggle_rail(cx));
        }))
        .on_action(cx.listener(|ws, _: &view::SortByNone, _, cx| {
            ws.with_listing(cx, |l, cx| l.set_sort(SortSpec::default(), cx));
        }))
        .on_action(cx.listener(|ws, _: &view::SortByName, _, cx| ws.sort_by(SortKey::Name, cx)))
        .on_action(cx.listener(|ws, _: &view::SortByKind, _, cx| ws.sort_by(SortKey::Kind, cx)))
        .on_action(cx.listener(|ws, _: &view::SortByDateModified, _, cx| {
            ws.sort_by(SortKey::DateModified, cx)
        }))
        .on_action(cx.listener(|ws, _: &view::SortByDateCreated, _, cx| {
            ws.sort_by(SortKey::DateCreated, cx)
        }))
        .on_action(cx.listener(|ws, _: &view::SortBySize, _, cx| ws.sort_by(SortKey::Size, cx)))
        .on_action(cx.listener(|ws, _: &view::SortByDateLastOpened, _, cx| {
            ws.sort_by(SortKey::DateLastOpened, cx)
        }))
}

fn register_window(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(cx.listener(|_, _: &app::About, _, cx| super::about::show(cx)))
        .on_action(cx.listener(|ws, _: &app::OpenSettings, window, cx| {
            crate::settings::open_from_workspace(ws, window, cx)
        }))
        .on_action(cx.listener(|_, _: &app::Minimize, window, _| window.minimize_window()))
        .on_action(cx.listener(|_, _: &app::Zoom, window, _| window.zoom_window()))
}
