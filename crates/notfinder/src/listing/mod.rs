//! The folder content of one tab: entries, arrangement, selection, view
//! mode, loading and live refresh (docs/specs/12-listing-views.md, 17).
//!
//! Files:
//! * `load.rs` — reading folders off the main thread, arranging, watching
//! * `selection.rs` — the pure selection model
//! * `keyboard.rs` — list keys and type-to-filter
//! * `mouse.rs` — clicks on rows, the ".." row and empty space
//! * `view_mode.rs` — which view renders the listing (one file per view)
//! * `list_view.rs`, `list_header.rs`, `columns.rs`, `rows.rs`,
//!   `hscroll.rs`, `scrollbar.rs`, `states.rs` — List view
//! * `icon_view.rs` — Icon view; `column_view.rs`, `column_state.rs` —
//!   Column view, `column_preview.rs` its preview column; `marquee.rs` —
//!   rubber-band selection; `sizes.rs` —
//!   folder totals; `views.rs` — their per-listing state and hooks;
//!   `view_keys.rs`, `view_actions.rs` — their keys and commands
//! * `filter.rs`, `filter_bar.rs` — the in-place filter (spec 31)
//! * `flat.rs` — flat view (spec 40 F22); `results.rs` — search results
//!   tabs (spec 40 F19) and the search area's navigation hook

mod column_preview;
mod column_state;
mod column_view;
pub(crate) mod columns;
mod drag_drop;
mod filter;
mod filter_bar;
mod flat;
mod gallery_view;
mod hscroll;
mod icon_view;
mod keyboard;
mod list_header;
mod list_view;
mod load;
mod marquee;
pub(crate) mod media;
mod mouse;
mod ops_state;
mod recents;
mod rename;
mod results;
mod rows;
mod scrollbar;
pub mod selection;
mod sizes;
mod states;
pub mod swipe;
mod toast_room;
mod trash;
pub mod view_actions;
mod view_keys;
pub mod view_mode;
mod views;

use std::sync::Arc;
use std::time::Instant;

use gpui::{
    div, prelude::*, App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Pixels,
    Point, Render, Subscription, UniformListScrollHandle, Window,
};
use nf_core::{Arrangement, Entry, ListError, SortSpec};

use crate::pane::TabLocation;
pub use results::refuse_in_results;
use selection::Selection;
pub use view_mode::ViewMode;

/// What the listing is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadState {
    /// Reading a folder that isn't shown yet.
    Loading {
        since: Instant,
    },
    Ready,
    Failed(ListError),
}

pub enum ListingEvent {
    /// Navigate the tab (a folder was opened, ".." clicked, ...). `reveal`
    /// names an item to select and scroll to once the folder is listed.
    Navigate {
        location: TabLocation,
        reveal: Option<String>,
    },
    /// Open a folder in a new tab of the same pane.
    OpenInNewTab(TabLocation),
    /// A local archive was opened: the workspace extracts it in place or
    /// hands it to its default app (spec 12 "Opening items").
    OpenArchive(std::path::PathBuf),
    /// A right-click. `item` is the display index under the pointer, or
    /// `None` for empty space. The context-menu module handles this.
    ContextMenu {
        position: Point<Pixels>,
        item: Option<usize>,
    },
    /// Contents or selection changed (status bar, inspector).
    Changed,
}

pub struct Listing {
    location: TabLocation,
    /// Raw entries as read.
    entries: Arc<Vec<Entry>>,
    /// Display order: indices into `entries`.
    order: Arc<Vec<u32>>,
    arranged_with: Arrangement,
    state: LoadState,
    selection: Selection,
    sort: SortSpec,
    view_mode: ViewMode,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    loader: load::Loader,
    /// Item to select and scroll to once a listing containing it arrives.
    pending_reveal: Option<String>,
    /// Whether this listing is in the active tab of a pane (watched).
    active: bool,
    /// Was in a background tab, so it may be out of date.
    stale: bool,
    /// When a single click last opened a folder (guards the second click of
    /// a double-click from acting in the new folder).
    last_click_navigation: Option<Instant>,
    scrollbar: scrollbar::ScrollbarState,
    _observe_prefs: Subscription,
    /// Gallery view state (filmstrip scroll).
    gallery: gallery_view::GalleryState,
    /// State of the List, Icon and Column views (`views.rs`).
    views: views::ViewState,
    /// Inline rename, drag state, pending selection (file operations).
    file_ops: ops_state::FileOpsState,
    /// The in-place filter (spec 31).
    filter: filter::FilterState,
    /// Flat view (spec 40 F22).
    flat: flat::FlatState,
    /// How much the Trash holds (spec 40 F33).
    trash: trash::TrashState,
}

impl EventEmitter<ListingEvent> for Listing {}

impl Focusable for Listing {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Listing {
    pub fn new(location: TabLocation, cx: &mut Context<Self>) -> Self {
        // Packages are listed as files; macOS decides what is one (F23).
        nf_core::package::set_probe(crate::platform::is_package);
        let observe_prefs = cx.observe_global::<crate::prefs::PrefsGlobal>(|this, cx| {
            if this.arrangement(cx) != this.arranged_with {
                this.rearrange(cx);
            }
            cx.notify();
        });
        let mut listing = Listing {
            location: location.clone(),
            entries: Arc::default(),
            order: Arc::default(),
            arranged_with: Arrangement::default(),
            state: LoadState::Loading {
                since: Instant::now(),
            },
            selection: Selection::default(),
            sort: SortSpec::default(),
            view_mode: ViewMode::default(),
            scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            loader: Default::default(),
            pending_reveal: None,
            active: false,
            stale: false,
            last_click_navigation: None,
            scrollbar: Default::default(),
            _observe_prefs: observe_prefs,
            gallery: Default::default(),
            views: Default::default(),
            file_ops: Default::default(),
            filter: Default::default(),
            flat: Default::default(),
            trash: Default::default(),
        };
        listing.navigate(location, None, cx);
        listing
    }

    pub fn location(&self) -> &TabLocation {
        &self.location
    }

    pub fn state(&self) -> &LoadState {
        &self.state
    }

    pub fn sort(&self) -> SortSpec {
        self.sort
    }

    pub fn view_mode(&self) -> ViewMode {
        self.view_mode
    }

    pub fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.view_mode != mode {
            let old = std::mem::replace(&mut self.view_mode, mode);
            self.on_view_mode_changed(old, cx);
            if mode == ViewMode::Gallery {
                self.enter_gallery(cx);
            }
            cx.emit(ListingEvent::Changed);
            cx.notify();
        }
    }

    /// Number of displayed items (without the ".." row).
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// The entry at display index `ix`.
    pub fn entry(&self, ix: usize) -> Option<&Entry> {
        self.order.get(ix).map(|&i| &self.entries[i as usize])
    }

    /// The listed entry at `path` (in Column view, of any column).
    pub fn entry_at_path(&self, path: &std::path::Path) -> Option<&Entry> {
        let item = self.find_item(path)?;
        self.column_entry(item.col, item.ix)
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// The selected entries in display order.
    pub fn selected_entries(&self) -> Vec<&Entry> {
        if let Some(column) = self.focused_deep_column() {
            return column.selected_entries();
        }
        self.selection
            .sorted()
            .into_iter()
            .filter_map(|ix| self.entry(ix))
            .collect()
    }

    /// The focused entry (anchor of keyboard moves, rename and Open). In
    /// Column view, the focused item of the focused column.
    pub fn focused_entry(&self) -> Option<&Entry> {
        if let Some(column) = self.focused_deep_column() {
            return column.focused_entry();
        }
        self.selection.focused().and_then(|ix| self.entry(ix))
    }

    /// Mark this listing as shown in a pane's active tab. Active listings are
    /// watched; a listing that becomes active is re-listed (spec 17).
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        // A tab that comes back to the front is re-listed: its folder wasn't
        // watched meanwhile (spec 17).
        if active && std::mem::take(&mut self.stale) && !self.loader.is_loading() {
            self.reload(cx);
        }
        if !active {
            self.stale = true;
        }
        self.restart_watch(cx);
    }

    /// The arrangement the preferences and the tab's sort ask for.
    fn arrangement(&self, cx: &App) -> Arrangement {
        let prefs = crate::prefs::prefs(cx);
        Arrangement {
            sort: self.view_sort(),
            folders_first: prefs.listing.folders_first,
            show_hidden: prefs.listing.show_hidden_files,
            grouping: self.view_grouping(cx),
        }
    }

    pub fn set_sort(&mut self, sort: SortSpec, cx: &mut Context<Self>) {
        if self.sort != sort {
            self.sort = sort;
            self.rearrange(cx);
        }
    }

    /// Rows before the first item: the ".." row when it is shown.
    fn row_offset(&self, cx: &App) -> usize {
        let show = crate::prefs::prefs(cx).explorer.show_parent_row
            && self.view_mode == ViewMode::List
            && self.location.parent().is_some()
            && !matches!(self.state, LoadState::Failed(_))
            && !self.is_filtering();
        usize::from(show)
    }

    fn select_and_reveal(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selection.click(ix);
        self.scroll_to(ix, cx);
    }

    /// Scroll display index `ix` into view (to the middle if it was hidden).
    fn scroll_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        let row = self.display_row(ix, cx);
        self.scroll
            .scroll_to_item(row, gpui::ScrollStrategy::Center);
        self.scrollbar.flash();
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(ListingEvent::Changed);
        cx.notify();
    }

    /// Open the item at display index `ix`: navigate into folders, open
    /// files and packages with their default app.
    pub fn open_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry(ix).cloned() {
            self.open_entry(entry, cx);
        }
    }

    /// Open `entry`: navigate into a folder, open a file or package.
    fn open_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if entry.is_navigable_dir() {
            if let Some(location) = self.location_of(&entry) {
                cx.emit(ListingEvent::Navigate {
                    location,
                    reveal: None,
                });
            }
            return;
        }
        match &self.location {
            location if opens_as_archive(location, &entry) => {
                cx.emit(ListingEvent::OpenArchive(entry.path.clone()));
            }
            location if location.has_mac_items() => {
                let path = entry.path.clone();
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
            TabLocation::Remote(remote) => crate::remote::open_file(remote, &entry, cx),
            _ => crate::notices::show(cx, "Opening files from this location isn't supported yet"),
        }
    }

    /// ⌘↓ / Open: the focused item only.
    pub fn open_focused(&mut self, cx: &mut Context<Self>) {
        if let Some(column) = self.focused_deep_column() {
            if let Some(entry) = column.focused_entry().cloned() {
                self.open_entry(entry, cx);
            }
        } else if let Some(ix) = self.selection.focused() {
            self.open_index(ix, cx);
        }
    }

    /// ⌘↩: open the focused folder in a new tab.
    pub fn open_focused_in_new_tab(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.focused_entry() else {
            return;
        };
        if entry.is_navigable_dir() {
            if let Some(location) = self.location_of(entry) {
                cx.emit(ListingEvent::OpenInNewTab(location));
            }
        }
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection.select_all(self.order.len());
        self.selection_changed(cx);
    }
}

/// Opening `entry` at `location` goes through the archive handling (spec
/// 12): a file on this Mac with a suffix Extract Here understands.
fn opens_as_archive(location: &TabLocation, entry: &Entry) -> bool {
    location.has_mac_items()
        && !entry.is_dir
        && nf_core::ops::archive::archive_kind(&entry.name).is_some()
}

impl Render for Listing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_rename(window, cx);
        let body = view_mode::render(self, window, cx);
        let filter_bar = filter_bar::render(self, window, cx);
        let element = div()
            .id("listing")
            .key_context("Listing")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.focus(&this.focus_handle);
                }),
            )
            .child(body)
            .child(views::measure(self.views.size.clone()))
            .children(filter_bar);
        view_keys::register(keyboard::register(element, cx), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::location::SearchQuery;

    #[test]
    fn local_archive_files_open_as_archives() {
        let here = TabLocation::local("/Users/me/Downloads");
        let results = TabLocation::SearchResults(SearchQuery {
            text: "proj".into(),
            scope: None,
            find: None,
        });
        let zip = Entry::synthetic("proj.zip", false);
        let tarball = Entry::synthetic("proj.tar.gz", false);
        assert!(opens_as_archive(&here, &zip));
        assert!(opens_as_archive(&here, &tarball));
        assert!(opens_as_archive(&results, &zip));
        assert!(opens_as_archive(&TabLocation::Recents, &zip));
        // Not an archive, a folder named like one, not a Mac folder.
        assert!(!opens_as_archive(
            &here,
            &Entry::synthetic("notes.txt", false)
        ));
        assert!(!opens_as_archive(
            &here,
            &Entry::synthetic("proj.zip", true)
        ));
        assert!(!opens_as_archive(&TabLocation::Settings, &zip));
    }
}
