//! The Get Info card (docs/specs/29-get-info.md, 32 §7): a modal with the
//! item's icon, name and details. The cheap details appear at once; the
//! signature, owner and folder total are filled in from the background.
//! Closes with Esc, Return, ⌘I, Done or a click on the backdrop; other keys
//! are swallowed while it is open.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, App, ClipboardItem, Context, DismissEvent, EventEmitter, FocusHandle,
    Focusable, FontWeight, IntoElement, KeyDownEvent, Render, SharedString, Task, Window,
};
use nf_core::dir_size::{dir_size, DirSize};
use nf_core::info::{owner_label, ItemInfo};
use nf_core::Entry;

use crate::pane::TabLocation;
use crate::theme::ActiveTheme;
use crate::ui::text_input as input;
use crate::workspace::overlays::Placement;
use crate::workspace::Workspace;

/// Entries a folder walk may visit before giving up.
const WALK_CAP: usize = 10_000_000;

/// The item Get Info describes: the selection's first item by path, else
/// the focused item, else the folder itself (not for search results,
/// Recents or the Trash).
fn target(ws: &Workspace, cx: &App) -> Option<Entry> {
    let listing = ws.active_listing(cx)?;
    let listing = listing.read(cx);
    let folder = match listing.location() {
        TabLocation::Local(folder) => Some(folder),
        TabLocation::SearchResults(_) | TabLocation::Recents | TabLocation::Trash => None,
        _ => return None,
    };
    let mut selected: Vec<&Entry> = listing.selected_entries();
    selected.sort_by(|a, b| a.path.cmp(&b.path));
    selected
        .first()
        .copied()
        .or(listing.focused_entry())
        .cloned()
        .or_else(|| {
            let folder = folder?;
            let mut entry = Entry::synthetic(&nf_core::entry::display_name(folder), true);
            entry.path = folder.clone();
            Some(entry)
        })
}

/// Items of local folders, search results, Recents and the Trash are
/// files on this Mac.
fn shows_local_items(ws: &Workspace, cx: &App) -> bool {
    ws.active_listing(cx)
        .is_some_and(|l| l.read(cx).location().has_mac_items())
}

/// ⌘I: open the card for the current target.
pub fn open(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    if !shows_local_items(ws, cx) {
        crate::notices::show(cx, "Get Info isn't available for this location");
        return;
    }
    let Some(entry) = target(ws, cx) else { return };
    let dialog = cx.new(|cx| GetInfo::new(entry, cx));
    ws.show_overlay(dialog, Placement::Modal, window, cx);
}

/// The context menu's Get Info: the card for the listed item at `path`.
pub fn open_path(
    ws: &mut Workspace,
    path: &std::path::Path,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if !shows_local_items(ws, cx) {
        return;
    }
    let entry = ws
        .active_listing(cx)
        .and_then(|l| l.read(cx).entry_at_path(path).cloned());
    if let Some(entry) = entry {
        let dialog = cx.new(|cx| GetInfo::new(entry, cx));
        ws.show_overlay(dialog, Placement::Modal, window, cx);
    }
}

pub struct GetInfo {
    focus_handle: FocusHandle,
    entry: Entry,
    info: Option<ItemInfo>,
    owner: Option<String>,
    /// `None` while the folder walk runs; `Some(None)` when it gave up.
    folder_total: Option<Option<(u64, usize)>>,
    cancel: Arc<AtomicBool>,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<DismissEvent> for GetInfo {}

impl Focusable for GetInfo {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Drop for GetInfo {
    fn drop(&mut self) {
        // Late results are discarded; stop the folder walk.
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl GetInfo {
    pub fn new(entry: Entry, cx: &mut Context<Self>) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let path = entry.path.clone();
        let details = cx.background_executor().spawn({
            let path = path.clone();
            async move {
                let info = crate::preview::info::gather(&path);
                let owner = info.exists.then(|| owner_label(info.uid, info.gid));
                (info, owner)
            }
        });
        let mut tasks = vec![cx.spawn(async move |this, cx| {
            let (info, owner) = details.await;
            this.update(cx, |this, cx| {
                this.info = Some(info);
                this.owner = Some(owner.unwrap_or_else(|| "--".into()));
                cx.notify();
            })
            .ok();
        })];
        if entry.is_dir {
            let walk = cx.background_executor().spawn({
                let cancel = cancel.clone();
                async move { dir_size(&path, WALK_CAP, &cancel) }
            });
            tasks.push(cx.spawn(async move |this, cx| {
                let total = match walk.await {
                    Ok(DirSize::Exact { bytes, entries }) => Some((bytes, entries)),
                    Ok(DirSize::Cancelled) => return,
                    Ok(DirSize::TooLarge) | Err(_) => None,
                };
                this.update(cx, |this, cx| {
                    this.folder_total = Some(total);
                    cx.notify();
                })
                .ok();
            }));
        }
        GetInfo {
            focus_handle: cx.focus_handle(),
            entry,
            info: None,
            owner: None,
            folder_total: None,
            cancel,
            _tasks: tasks,
        }
    }

    fn path(&self) -> PathBuf {
        self.entry.path.clone()
    }

    fn copy_path(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(
            self.path().to_string_lossy().into_owned(),
        ));
        crate::notices::show(cx, "Path copied");
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let path = self.path();
        cx.background_executor()
            .spawn(async move { crate::platform::reveal_in_finder(&[path]) })
            .detach();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform && keystroke.key == "i" {
            cx.emit(DismissEvent);
        }
        cx.stop_propagation();
    }

    fn rows(&self) -> Vec<(&'static str, String)> {
        match &self.info {
            Some(info) => info.get_info_rows(self.folder_total, self.owner.as_deref()),
            None => vec![("Kind", self.entry.kind.to_string()), ("Size", "…".into())],
        }
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let hover = theme.hover;
    div()
        .id(id)
        .px(px(12.))
        .py(px(4.))
        .rounded(px(6.))
        .text_size(px(13.))
        .cursor_pointer()
        .when(primary, |d| d.bg(theme.accent).text_color(theme.on_accent))
        .when(!primary, |d| {
            d.border_1()
                .border_color(theme.border_strong)
                .text_color(theme.text)
                .hover(move |s| s.bg(hover))
        })
        .child(label)
}

impl Render for GetInfo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let icon = crate::icons::entry_icon_at(&self.entry, true, 48, cx);
        let name: SharedString = if self.entry.path == std::path::Path::new("/") {
            crate::sidebar::boot_volume_name(cx).into()
        } else {
            self.entry.name.clone().into()
        };
        let rows = self.rows();
        div()
            .id("get-info")
            // Browser shortcuts require `!TextInput`: with it in the key
            // context they stay quiet while the card is open. Return and
            // Esc arrive as the text field's Submit / Cancel.
            .key_context("GetInfo TextInput")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &input::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|_, _: &input::Submit, _, cx| cx.emit(DismissEvent)))
            .on_key_down(cx.listener(Self::on_key_down))
            .w(px(420.))
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .rounded(px(12.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(48.))
                            .children(icon.map(|i| img(i).size(px(48.)))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    ),
            )
            .child(crate::preview::info::rows(&rows, 84., &theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button("get-info-copy", "Copy Path", false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_path(cx))),
                    )
                    .child(
                        button("get-info-reveal", "Reveal in Finder", false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.reveal(cx))),
                    )
                    .child(
                        button("get-info-done", "Done", true, cx)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    ),
            )
    }
}
