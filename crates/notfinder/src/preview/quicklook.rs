//! Quick Look (spec 22 "Quick Look", spec 32 §5): ⇧Space and ⌘Y show the
//! system Quick Look panel for the selection (or the focused item), local
//! items only. While it is open the panel follows the selection, and arrow
//! keys pressed in the panel move the list.

use std::path::PathBuf;

use gpui::{App, Window};

use crate::listing::Listing;

/// The items Quick Look shows: the selection sorted by path, else the
/// focused item. Empty for remote tabs (search results and Recents are
/// files on this Mac).
pub fn targets(listing: &Listing) -> Vec<PathBuf> {
    if !listing.location().has_mac_items() {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = listing
        .selected_entries()
        .into_iter()
        .map(|e| e.path.clone())
        .collect();
    if paths.is_empty() {
        paths.extend(listing.focused_entry().map(|e| e.path.clone()));
    }
    paths.sort();
    paths
}

/// The window's content NSView, for native panels and views.
pub fn ns_view(window: &Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view.as_ptr()),
        _ => None,
    }
}

/// ⇧Space / ⌘Y: open the panel, or close it if it is open.
pub fn toggle(listing: &Listing, window: &Window, _cx: &App) {
    if crate::platform::quicklook::is_visible() {
        crate::platform::quicklook::close();
        return;
    }
    show_paths(&targets(listing), window);
}

/// The context menu's Quick Look: open the panel on `paths`.
pub fn show_paths(paths: &[PathBuf], window: &Window) {
    if paths.is_empty() {
        return;
    }
    if let Some(view) = ns_view(window) {
        // SAFETY: GPUI's window handle points at the live content NSView;
        // actions run on the main thread.
        unsafe { crate::platform::quicklook::show(view, paths) };
    }
}

/// Keep an open panel on the current selection.
pub fn follow(listing: &Listing) {
    if crate::platform::quicklook::is_visible() {
        let paths = targets(listing);
        if !paths.is_empty() {
            crate::platform::quicklook::update(&paths);
        }
    }
}
