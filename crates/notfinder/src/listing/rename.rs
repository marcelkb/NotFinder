//! Inline rename (spec 12 and 20 "Inline rename"): the item's name cell
//! becomes a text field with the whole name selected, validated live; an
//! invalid name turns the text red, shows a pill near the bottom of the
//! pane, and Return does nothing. Return renames exclusively (undoable),
//! Esc or a click elsewhere cancels.
//!
//! Every view shows the field with [`Listing::rename_field`] (Column view:
//! [`Listing::rename_field_at`]) in place of the item's name, and the pill
//! with [`Listing::rename_pill`]. The field must be rendered inside the
//! listing so keys reach it.
//!
//! Items are found by path, so a search hit (spec 40 F19), a flat-view
//! entry (F22) or an item of a Column view column renames the file in its
//! own folder.

use crate::pane::TabLocation;
use std::path::{Path, PathBuf};

use gpui::{
    div, prelude::*, px, AnyElement, AppContext, Context, Entity, Focusable, IntoElement,
    MouseButton, Subscription, Window,
};
use nf_core::ops::rename::{self as rules, Commit, NameCase, NameHint, NameProblem};
use nf_core::ops::{Record, Step};

use super::drag_drop::ItemRef;
use super::Listing;
use crate::actions::selection as sel;
use crate::theme::ActiveTheme;
use crate::ui::{TextInput, TextInputEvent};

pub struct RenameState {
    /// The file name when the rename started.
    name: String,
    path: PathBuf,
    input: Entity<TextInput>,
    problem: Option<NameProblem>,
    /// Shown while there is no problem; Return still renames.
    hint: Option<NameHint>,
    /// How the folder's volume compares names; insensitive until known.
    case: NameCase,
    /// Focus and event wiring happen at the next render (they need the
    /// window).
    wired: bool,
    _subscriptions: Vec<Subscription>,
}

/// The listing name of an item after its file was renamed to `new_name`:
/// flat view names items by relative path (`sub/a.txt` → `sub/b.txt`).
pub fn renamed_entry_name(old_entry_name: &str, new_name: &str) -> String {
    match old_entry_name.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{new_name}"),
        None => new_name.to_string(),
    }
}

impl Listing {
    pub fn is_renaming(&self) -> bool {
        self.file_ops.rename.is_some()
    }

    /// Whether the item at `path` is being renamed.
    pub(super) fn is_renaming_path(&self, path: &Path) -> bool {
        self.file_ops
            .rename
            .as_ref()
            .is_some_and(|state| state.path == path)
    }

    /// F2, Return, the context menu: rename the focused item (in Column
    /// view, of the focused column).
    pub fn start_rename_focused(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.focused_entry().map(|e| e.path.clone()) {
            self.start_rename_path(&path, cx);
        }
    }

    /// Rename the item called `name`, if it is listed.
    pub fn start_rename_named(&mut self, name: &str, cx: &mut Context<Self>) {
        let path = self
            .order
            .iter()
            .map(|&i| &self.entries[i as usize])
            .find(|e| e.name == name)
            .map(|e| e.path.clone());
        if let Some(path) = path {
            self.start_rename_path(&path, cx);
        }
    }

    /// Where the item at `path` is listed: in the listing, or in Column
    /// view in one of the further columns.
    pub(super) fn find_item(&self, path: &Path) -> Option<ItemRef> {
        if let Some(ix) = self
            .order
            .iter()
            .position(|&i| self.entries[i as usize].path == path)
        {
            return Some(ItemRef::listing(ix));
        }
        self.views
            .columns
            .list
            .iter()
            .enumerate()
            .find_map(|(k, column)| {
                (0..column.len())
                    .position(|ix| column.entry(ix).is_some_and(|e| e.path == path))
                    .map(|ix| ItemRef { col: k + 1, ix })
            })
    }

    /// Rename the listed item at `path`.
    pub fn start_rename_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(refusal) = crate::remote::rename_refusal(&self.location) {
            crate::notices::show(cx, refusal);
            return;
        }
        if !self.shows_local_items() && !matches!(self.location, TabLocation::Remote(_)) {
            crate::notices::show(cx, "Renaming isn't available here yet");
            return;
        }
        let Some(item) = self.find_item(path) else {
            return;
        };
        let name = nf_core::entry::display_name(path);
        if let Some(selection) = self.column_selection_mut(item.col) {
            selection.click(item.ix);
        }
        if item.col == 0 {
            self.scroll_to(item.ix, cx);
        } else {
            self.views.columns.focus = item.col;
            self.reveal_in_column(item.col, cx);
        }
        let len = name.len();
        let input = cx.new(|cx| TextInput::new(cx).with_text(name.clone()));
        input.update(cx, |input, cx| input.select(0..len, cx));
        self.file_ops.rename = Some(RenameState {
            name,
            path: path.to_path_buf(),
            input,
            problem: None,
            hint: None,
            case: NameCase::Insensitive,
            wired: false,
            _subscriptions: Vec::new(),
        });
        self.learn_name_case(path.to_path_buf(), cx);
        self.selection_changed(cx);
    }

    /// Ask the volume off the UI thread whether names differ by case, for
    /// the rename of `path` (a network volume can be slow to answer).
    fn learn_name_case(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(folder) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        let task = cx
            .background_executor()
            .spawn(async move { NameCase::of_folder(&folder) });
        cx.spawn(async move |this, cx| {
            let case = task.await;
            this.update(cx, |this, cx| {
                if let Some(state) = this.file_ops.rename.as_mut() {
                    if state.path == path {
                        state.case = case;
                        this.rename_changed(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Close the field without renaming.
    pub fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.file_ops.rename.take().is_some() {
            cx.notify();
        }
    }

    /// Called while rendering: focus the field and listen to it once, and
    /// drop a rename whose item is no longer listed here.
    pub(super) fn prepare_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self
            .file_ops
            .rename
            .as_ref()
            .is_some_and(|state| self.find_item(&state.path).is_some());
        if !listed {
            if self.file_ops.rename.take().is_some() {
                window.focus(&self.focus_handle);
            }
            return;
        }
        let Some(state) = self.file_ops.rename.as_mut() else {
            return;
        };
        if state.wired {
            return;
        }
        state.wired = true;
        let handle = state.input.focus_handle(cx);
        let blur = cx.on_blur(&handle, window, |this, _, cx| this.cancel_rename(cx));
        let events = cx.subscribe_in(
            &state.input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.rename_changed(cx),
                TextInputEvent::Submit => this.commit_rename(window, cx),
                TextInputEvent::Cancel => {
                    this.cancel_rename(cx);
                    window.focus(&this.focus_handle);
                }
            },
        );
        state._subscriptions = vec![blur, events];
        cx.defer_in(window, move |_, window, _| window.focus(&handle));
    }

    /// The names in the folder that holds `path` (as far as they are
    /// listed here): the listing's items in that folder and, in Column
    /// view, the column that lists it.
    fn sibling_names(&self, path: &Path) -> Vec<String> {
        let parent = path.parent();
        let mut names: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.path.parent() == parent)
            .map(|e| nf_core::entry::display_name(&e.path))
            .collect();
        for column in &self.views.columns.list {
            if Some(column.path.as_path()) == parent {
                names.extend(column.names().map(str::to_string));
            }
        }
        names
    }

    fn validate_rename(&self, cx: &gpui::App) -> Option<(String, Option<NameProblem>)> {
        let state = self.file_ops.rename.as_ref()?;
        let text = state.input.read(cx).text().to_string();
        let siblings = self.sibling_names(&state.path);
        let problem = rules::validate(
            &text,
            &state.name,
            siblings.iter().map(String::as_str),
            state.case,
        )
        .err();
        Some((text, problem))
    }

    fn rename_changed(&mut self, cx: &mut Context<Self>) {
        let Some((text, problem)) = self.validate_rename(cx) else {
            return;
        };
        let error = cx.theme().error;
        if let Some(state) = self.file_ops.rename.as_mut() {
            let hint = rules::hint(&text, &state.name);
            if state.hint != hint {
                state.hint = hint;
                cx.notify();
            }
            if state.problem != problem {
                state.problem = problem;
                // The typed name turns red while it can't be used.
                let color = problem.is_some().then_some(error);
                state
                    .input
                    .update(cx, |input, cx| input.set_text_color(color, cx));
                cx.notify();
            }
        }
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, problem)) = self.validate_rename(cx) else {
            return;
        };
        if problem.is_some() {
            // Return does nothing while the name is invalid.
            self.rename_changed(cx);
            return;
        }
        let Some(state) = self.file_ops.rename.take() else {
            return;
        };
        window.focus(&self.focus_handle);
        cx.notify();
        let Commit::Rename(new_name) = rules::commit(&text, &state.name) else {
            return;
        };
        // How the listing will name the renamed item (flat view: by
        // relative path), when it is an item of the listing itself.
        let item = self.find_item(&state.path);
        let entry_name = item
            .filter(|item| item.col == 0)
            .and_then(|item| self.entry(item.ix))
            .map(|e| renamed_entry_name(&e.name, &new_name));
        // In Column view, the folder of the further column that lists it.
        let column_folder = item
            .filter(|item| item.col > 0)
            .and_then(|item| self.column_folder(item.col));
        // Search results, Recents and nested flat-view items aren't watched.
        let relist = self.location.is_results() || self.is_flat();
        let (path, old) = (state.path, state.name);
        if matches!(self.location, TabLocation::Remote(_)) {
            let location = self.location.clone();
            crate::remote::rename_inline(cx.entity(), location, old, new_name, cx);
            return;
        }
        let task = cx.background_executor().spawn(async move {
            match rules::rename(&path, &new_name) {
                Ok(to) => Ok((path, to, new_name)),
                Err(e) => Err(nf_core::ops::sys::reason_at(&e, &path)),
            }
        });
        cx.spawn(async move |this, cx| match task.await {
            Ok((from, to, new_name)) => {
                cx.update(|cx| {
                    let mut record = Record::new(nf_core::ops::journal::rename_label(
                        std::slice::from_ref(&new_name),
                    ));
                    record.steps.push(Step::Renamed { from, to });
                    crate::ops::history::record(cx, record);
                })
                .ok();
                this.update(cx, |this, cx| {
                    if let Some(name) = entry_name {
                        this.select_names(vec![name], cx);
                    }
                    if let Some(folder) = column_folder {
                        this.select_in_column(&folder, new_name, cx);
                    }
                    if relist {
                        this.reload(cx);
                    }
                })
                .ok();
            }
            Err(reason) => {
                cx.update(|cx| {
                    crate::notices::show_error(cx, format!("Couldn't rename “{old}”: {reason}"))
                })
                .ok();
            }
        })
        .detach();
    }

    /// The text field for display index `ix` while it is being renamed.
    pub fn rename_field(&self, ix: usize, cx: &gpui::App) -> Option<AnyElement> {
        self.rename_field_at(ItemRef::listing(ix), cx)
    }

    /// [`Self::rename_field`] for an item of any Column view column.
    pub(super) fn rename_field_at(&self, item: ItemRef, cx: &gpui::App) -> Option<AnyElement> {
        let state = self.file_ops.rename.as_ref()?;
        if self.column_entry(item.col, item.ix)?.path != state.path {
            return None;
        }
        let theme = cx.theme();
        let border = if state.problem.is_some() {
            theme.error
        } else {
            theme.accent
        };
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h(px(20.))
                .px(px(4.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .bg(theme.background)
                .border_1()
                .border_color(border)
                .text_color(theme.text)
                // Clicks in the field stay in the field (no row click, no
                // focus change, no drag).
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // While renaming, list keys don't move the selection.
                .on_action(|_: &sel::SelectNext, _, _| {})
                .on_action(|_: &sel::SelectPrevious, _, _| {})
                .on_action(|_: &sel::ExtendNext, _, _| {})
                .on_action(|_: &sel::ExtendPrevious, _, _| {})
                .on_action(|_: &sel::SelectFirst, _, _| {})
                .on_action(|_: &sel::SelectLast, _, _| {})
                .on_action(|_: &sel::ExtendFirst, _, _| {})
                .on_action(|_: &sel::ExtendLast, _, _| {})
                .on_action(|_: &sel::PageUp, _, _| {})
                .on_action(|_: &sel::PageDown, _, _| {})
                .on_action(|_: &sel::ExtendPageUp, _, _| {})
                .on_action(|_: &sel::ExtendPageDown, _, _| {})
                .child(state.input.clone())
                .into_any_element(),
        )
    }

    /// The pill explaining why the typed name can't be used, or else what
    /// to know about it, at the bottom centre of the pane.
    pub fn rename_pill(&self, cx: &gpui::App) -> Option<AnyElement> {
        let state = self.file_ops.rename.as_ref()?;
        let theme = cx.theme();
        let (message, color) = match (state.problem, state.hint) {
            (Some(problem), _) => (problem.message(), theme.error),
            (None, Some(hint)) => (hint.message(), theme.accent),
            (None, None) => return None,
        };
        Some(
            div()
                .absolute()
                .bottom(px(16.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(14.))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(color)
                        .shadow_md()
                        .text_size(px(12.))
                        .text_color(theme.text)
                        .child(div().text_color(color).child("⚠"))
                        .child(message),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_entry_names() {
        assert_eq!(renamed_entry_name("a.txt", "b.txt"), "b.txt");
        assert_eq!(
            renamed_entry_name("sub/deep/a.txt", "b.txt"),
            "sub/deep/b.txt"
        );
    }
}
