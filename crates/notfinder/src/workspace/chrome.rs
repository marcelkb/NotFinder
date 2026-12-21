//! The workspace's window chrome state and commands: the split canvas,
//! tab and path bar menus, the terminal bar, the session saver
//! (specs 11, 14, 16).
//!
//! `Workspace` keeps one [`ChromeState`]; `register` adds the chrome's
//! command handlers and `on_chrome_pane_event` handles the pane events
//! the chrome is responsible for.

use gpui::{
    prelude::*, ClipboardItem, Context, Div, Entity, EntityId, Pixels, Point, Stateful,
    Subscription, Window,
};

use super::Workspace;
use crate::actions::{chrome, tabs};
use crate::pane::menus;
use crate::pane::split::SplitState;
use crate::pane::{Pane, PaneEvent, TabLocation};
use crate::terminal_bar::{TerminalBar, TerminalEvent};
use crate::ui::MenuEntry;

pub struct ChromeState {
    pub split: SplitState,
    pub(super) pane_subscriptions: Vec<(EntityId, Subscription)>,
    pub terminal: Entity<TerminalBar>,
    pub(super) session: super::session::SessionSaver,
    /// Inspector width, saved with the session (260–1100 px). The inspector
    /// reads and sets it.
    pub inspector_width: f32,
    /// The frame rate meter (General › Developer).
    pub(super) fps: super::fps::FpsMeter,
    /// The drawn menu bar off macOS (`menu_bar.rs`).
    pub(super) menu_bar: super::menu_bar::MenuBarState,
    _subscriptions: Vec<Subscription>,
}

impl ChromeState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let terminal = cx.new(TerminalBar::new);
        let terminal_events = cx.subscribe_in(&terminal, window, Workspace::on_terminal_event);
        ChromeState {
            split: SplitState::default(),
            pane_subscriptions: Vec::new(),
            terminal,
            session: Default::default(),
            inspector_width: super::session::DEFAULT_INSPECTOR_WIDTH,
            fps: Default::default(),
            menu_bar: Default::default(),
            _subscriptions: vec![terminal_events],
        }
    }
}

impl Workspace {
    /// Show `entries` as a menu at `position`. The shared menu view (spec 21,
    /// `context_menu/`) renders `Vec<ui::MenuEntry>`; connect it here.
    pub fn show_menu(
        &mut self,
        entries: Vec<MenuEntry>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = window.focused(cx);
        let menu =
            cx.new(|cx| crate::ui::menu::ContextMenu::new(entries, position, cx).hints_for(focus));
        self.show_overlay(
            menu,
            super::overlays::Placement::At(Point::default()),
            window,
            cx,
        );
    }

    /// Pane events the chrome handles (called from `on_pane_event`).
    pub(super) fn on_chrome_pane_event(
        &mut self,
        pane: &Entity<Pane>,
        event: &PaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.pane_index(pane.entity_id()) else {
            return;
        };
        match event {
            PaneEvent::TabDropped { drag, index: at } => {
                self.chrome.split.tab_drag = false;
                self.drop_tab(drag, index, *at, window, cx);
            }
            PaneEvent::CloseTabRequested { index: tab } => {
                self.close_tab_at(index, *tab, window, cx)
            }
            PaneEvent::TabMenu {
                position,
                index: tab,
            } => {
                let count = pane.read(cx).tab_count();
                let entries = menus::tab_menu(pane.entity_id(), *tab, count);
                self.show_menu(entries, *position, window, cx);
            }
            PaneEvent::PathBarMenu { position } => {
                let location = self.active_tab(cx).read(cx).location().clone();
                self.show_menu(menus::path_bar_menu(&location), *position, window, cx);
            }
            PaneEvent::FolderActions { position } => {
                // A Mac folder: the command palette on that folder with its
                // ⌘K actions open (spec 14, 30 §2). Remote folders: a menu.
                let location = self.active_tab(cx).read(cx).location().clone();
                match location {
                    TabLocation::Local(path) => {
                        crate::search::open_palette_for_folder(self, path, window, cx)
                    }
                    location => {
                        self.show_menu(menus::folder_actions_menu(&location), *position, window, cx)
                    }
                }
            }
            PaneEvent::ShowMenu { entries, position } => {
                if let Some(entries) = entries.borrow_mut().take() {
                    self.show_menu(entries, *position, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Things that follow the active tab: status bar, terminal prompt, the
    /// last folder remembered for the next launch.
    pub(super) fn sync_chrome(&mut self, cx: &mut Context<Self>) {
        let location = self.active_tab(cx).read(cx).location().clone();
        self.status_bar
            .update(cx, |s, cx| s.set_location(location.clone(), cx));
        self.chrome
            .terminal
            .update(cx, |t, cx| t.set_location(location, cx));
        self.note_last_folder(cx);
    }

    /// The ⇧⌘G / ⌘L path editor in the active tab's path bar. Returns false
    /// when the tab has no path bar (the Go to Folder dialog is used then).
    pub(super) fn edit_path_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.active_tab(cx)
            .update(cx, |tab, cx| tab.edit_path(window, cx))
    }

    fn with_pane_id(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Pane, &mut Window, &mut Context<Pane>),
    ) {
        if let Some(ix) = self.pane_index(id) {
            let pane = self.panes[ix].clone();
            self.activate_pane(ix, window, cx);
            pane.update(cx, |pane, cx| f(pane, window, cx));
        }
    }

    fn copy_folder_path(&mut self, cx: &mut Context<Self>) {
        let location = self.active_tab(cx).read(cx).location().clone();
        let text = match &location {
            TabLocation::Local(path) => path.display().to_string(),
            TabLocation::Remote(remote) => remote.vfs.display_url(&remote.path),
            _ => return,
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        crate::notices::show(cx, "Path copied");
    }

    fn reveal_folder(&mut self, cx: &mut Context<Self>) {
        let location = self.active_tab(cx).read(cx).location().clone();
        if let Some(path) = location.local_path().map(|p| p.to_path_buf()) {
            cx.background_executor()
                .spawn(async move { crate::platform::reveal_in_finder(&[path]) })
                .detach();
        }
    }

    fn on_terminal_event(
        &mut self,
        _terminal: &Entity<TerminalBar>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::Cd(path) => {
                let location = TabLocation::Local(path.clone());
                self.active_tab(cx)
                    .update(cx, |tab, cx| tab.navigate(location, None, cx));
            }
            TerminalEvent::Finished => {
                self.active_tab(cx).update(cx, |tab, cx| tab.refresh(cx));
            }
            TerminalEvent::Blur => self.active_pane().read(cx).focus_active(window, cx),
        }
    }
}

/// Handlers for the chrome's commands. Called from `workspace/actions.rs`.
pub(super) fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(cx.listener(|ws, a: &tabs::NewTabIn, window, cx| {
            ws.with_pane_id(a.pane, window, cx, |pane, window, cx| {
                pane.new_tab(window, cx)
            });
        }))
        .on_action(cx.listener(|ws, a: &tabs::DuplicateTabAt, window, cx| {
            let index = a.index;
            ws.with_pane_id(a.pane, window, cx, |pane, window, cx| {
                pane.duplicate_tab(index, window, cx)
            });
        }))
        .on_action(cx.listener(|ws, a: &tabs::CloseTabAt, window, cx| {
            if let Some(ix) = ws.pane_index(a.pane) {
                ws.close_tab_at(ix, a.index, window, cx);
            }
        }))
        .on_action(cx.listener(|ws, a: &tabs::CloseOtherTabs, window, cx| {
            let index = a.index;
            ws.with_pane_id(a.pane, window, cx, |pane, window, cx| {
                pane.close_other_tabs(index, window, cx)
            });
        }))
        .on_action(cx.listener(|ws, _: &tabs::SplitRight, window, cx| {
            let pane = ws.active_pane;
            let index = ws.active_pane().read(cx).active_index();
            ws.split_tab(pane, index, window, cx);
        }))
        .on_action(cx.listener(|ws, _: &chrome::CopyFolderPath, _, cx| ws.copy_folder_path(cx)))
        .on_action(cx.listener(|ws, _: &chrome::RevealFolderInFinder, _, cx| ws.reveal_folder(cx)))
        .on_action(cx.listener(|_, _: &chrome::ToggleTerminalBar, _, cx| {
            crate::prefs::update(cx, |p| p.terminal.enabled = !p.terminal.enabled);
        }))
        .on_action(cx.listener(|ws, _: &chrome::FocusTerminalBar, window, cx| {
            crate::prefs::update(cx, |p| p.terminal.enabled = true);
            ws.chrome.terminal.update(cx, |t, cx| t.focus(window, cx));
        }))
}
