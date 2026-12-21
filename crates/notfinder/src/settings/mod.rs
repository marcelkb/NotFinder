//! Settings (docs/specs/34-settings.md): the Settings window (760 × 560)
//! and Settings as a tab, one [`SettingsView`] each, sharing the live
//! state in `PrefsGlobal`, `ThemeGlobal` and `KeymapGlobal`.
//!
//! Files: `window.rs` (opening the window or the tab), `general.rs`,
//! `keybinds.rs` and `customization/` (one per page), `widgets.rs` (cards,
//! rows, switches), `capture.rs` (hex entry and shortcut recording),
//! `shortcuts.rs` (the F1 shortcut reference overlay), `search.rs` (the
//! search field's index and results).
//!
//! Every control applies immediately and persists at once.

mod capture;
mod customization;
mod devtools;
mod general;
mod keybinds;
mod modal;
mod search;
pub mod shortcuts;
pub(crate) mod widgets;
mod window;

use gpui::{
    div, prelude::*, px, Action, AnyElement, AnyWindowHandle, App, Context, Div, Entity,
    FocusHandle, Focusable, FontWeight, IntoElement, KeystrokeEvent, Render, ScrollHandle,
    SharedString, Stateful, Subscription, Window,
};

pub use window::{open, open_from_workspace, tab_focus_handle, tab_view};

use crate::actions::{app, file_ops, navigation as nav, selection as sel, view};
use crate::theme::ActiveTheme;
use crate::ui::{TextInput, TextInputEvent};
use capture::Capture;

/// Developer tool: with `NF_SETTINGS_PAGE` set, Settings opens on that
/// page when the first main window appears (see
/// [`SettingsView::open_requested_page`]).
pub fn init(cx: &mut App) {
    if std::env::var_os("NF_SETTINGS_PAGE").is_none() {
        return;
    }
    let opened = std::cell::Cell::new(false);
    cx.observe_new::<crate::workspace::Workspace>(move |ws, window, cx| {
        let Some(window) = window else {
            return;
        };
        if opened.replace(true) {
            return;
        }
        if crate::prefs::prefs(cx).explorer.open_settings_in_tab {
            // Before the window's first frame, so it shows the tab.
            ws.open_settings_tab(window, cx);
        } else {
            cx.defer(open);
        }
    })
    .detach();
}

/// The pages in rail order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Keybinds,
    Customization,
}

impl Page {
    const ALL: [Page; 3] = [Page::General, Page::Keybinds, Page::Customization];

    fn title(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Keybinds => "Keybinds",
            Page::Customization => "Customization",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Page::General => "⚙",
            Page::Keybinds if cfg!(target_os = "macos") => "⌘",
            Page::Keybinds => "⌨",
            Page::Customization => "◐",
        }
    }

    /// Section links shown under the active page; card `i` is content
    /// block `i + 1` (block 0 is the page header).
    fn sections(self) -> &'static [&'static str] {
        match self {
            Page::General => general::SECTIONS,
            Page::Keybinds => &[],
            Page::Customization => customization::sections(),
        }
    }
}

pub struct SettingsView {
    focus_handle: FocusHandle,
    /// Shown in its own window (Esc closes it) rather than as a tab.
    in_window: bool,
    page: Page,
    /// The section link last clicked (highlighted in the rail).
    section: Option<usize>,
    scroll: ScrollHandle,
    capture: Option<Capture>,
    /// The window this view is drawn in (updated every frame).
    window: Option<AnyWindowHandle>,
    blur: Option<Subscription>,
    /// The search field at the top of the rail and what it holds; while
    /// it isn't empty the content shows the results (search.rs).
    search: Entity<TextInput>,
    query: String,
    _search_events: Subscription,
    _interceptor: Subscription,
    /// A dialog over the Settings window (modal.rs).
    modal: Option<modal::Modal>,
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsView {
    pub fn new(in_window: bool, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.intercept(event, window, cx));
            }
        });
        general::FolderApp::ensure_loaded(cx);
        let search = cx.new(|cx| TextInput::new(cx).with_placeholder("Search settings"));
        let search_events = cx.subscribe(&search, |this, input, event, cx| match event {
            TextInputEvent::Changed => {
                this.query = input.read(cx).text().to_string();
                cx.notify();
            }
            TextInputEvent::Cancel => this.clear_search(cx),
            TextInputEvent::Submit => {}
        });
        let mut view = SettingsView {
            focus_handle: cx.focus_handle(),
            in_window,
            page: Page::General,
            section: None,
            scroll: ScrollHandle::new(),
            capture: None,
            window: None,
            blur: None,
            search,
            query: String::new(),
            _search_events: search_events,
            _interceptor: interceptor,
            modal: None,
        };
        view.open_requested_page();
        view
    }

    /// Developer tool: `NF_SETTINGS_PAGE=customization:2` opens Settings on
    /// that page (and section number), for screenshots and smoke tests.
    fn open_requested_page(&mut self) {
        self.capture = devtools::requested_state();
        let Ok(request) = std::env::var("NF_SETTINGS_PAGE") else {
            return;
        };
        let (page, section) = request.split_once(':').unwrap_or((&request, ""));
        let Some(page) = Page::ALL
            .into_iter()
            .find(|p| p.title().eq_ignore_ascii_case(page))
        else {
            return;
        };
        self.page = page;
        if let Ok(section) = section.parse::<usize>() {
            if section < page.sections().len() {
                self.section = Some(section);
                self.scroll.scroll_to_top_of_item(section + 1);
            }
        }
    }

    /// Keys pressed in this view's window: the active capture gets them all;
    /// otherwise a bare Esc closes the Settings window (F05).
    fn intercept(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.window != Some(window.window_handle()) {
            return;
        }
        if self.capture.is_some() {
            cx.stop_propagation();
            self.on_capture_key(&event.keystroke, cx);
            return;
        }
        let editing_text = event.context_stack.iter().any(|c| c.contains("TextInput"));
        if capture::esc_closes_window(&event.keystroke, editing_text, false, self.in_window) {
            cx.stop_propagation();
            window.remove_window();
        }
    }

    fn on_capture_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        match self.capture.clone() {
            Some(Capture::Hex { target, typed, .. }) => {
                customization::on_hex_key(self, target, typed, keystroke, cx)
            }
            Some(Capture::Record { id }) => keybinds::on_record_key(self, id, keystroke, cx),
            None => {}
        }
    }

    /// Start a capture and take the keyboard.
    fn start_capture(&mut self, capture: Capture, window: &mut Window, cx: &mut Context<Self>) {
        self.capture = Some(capture);
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn cancel_capture(&mut self, cx: &mut Context<Self>) {
        if self.capture.take().is_some() {
            cx.notify();
        }
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.section = None;
        self.capture = None;
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn show_section(&mut self, index: usize, cx: &mut Context<Self>) {
        self.section = Some(index);
        self.scroll.scroll_to_top_of_item(index + 1);
        cx.notify();
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.query.clear();
        self.search.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// A search result was clicked: leave the search and show the
    /// setting's page at its section.
    fn open_result(&mut self, entry: &search::Entry, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(cx);
        self.show_page(entry.page, cx);
        if let Some(index) = entry.section_index() {
            self.show_section(index, cx);
        }
        window.focus(&self.focus_handle);
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let mut rail = div()
            .w(px(184.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(12.))
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .px(px(8.))
                    .pb(px(10.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text)
                    .child("Settings"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .mb(px(8.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .child(self.search.clone()),
            );
        for page in Page::ALL {
            let active = page == self.page;
            let hover = theme.hover;
            rail = rail.child(
                div()
                    .id(SharedString::from(format!(
                        "settings-page-{}",
                        page.title()
                    )))
                    .px(px(8.))
                    .py(px(5.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.surface).text_color(theme.text))
                    .when(!active, |d| {
                        d.text_color(theme.text_muted).hover(move |s| s.bg(hover))
                    })
                    .child(
                        div()
                            .w(px(16.))
                            .text_center()
                            .text_color(if active { theme.accent } else { theme.text_dim })
                            .child(page.glyph()),
                    )
                    .child(page.title())
                    .on_click(cx.listener(move |this, _, _, cx| this.show_page(page, cx))),
            );
            if active {
                for (i, name) in page.sections().iter().enumerate() {
                    let selected = self.section == Some(i);
                    rail = rail.child(
                        div()
                            .id(("settings-section", i))
                            .ml(px(24.))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .text_size(px(12.))
                            .cursor_pointer()
                            .text_color(if selected {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .when(selected, |d| d.bg(theme.hover))
                            .hover(move |s| s.bg(hover))
                            .child(*name)
                            .on_click(cx.listener(move |this, _, _, cx| this.show_section(i, cx))),
                    );
                }
            }
        }
        rail
    }

    /// A thin thumb showing the scroll position (drawn over the content).
    fn render_scrollbar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let viewport = self.scroll.bounds().size.height;
        let max = self.scroll.max_offset().height;
        if max <= px(1.) || viewport <= px(0.) {
            return None;
        }
        let content = viewport + max;
        let thumb = (viewport * (viewport / content)).max(px(28.));
        let progress = (-self.scroll.offset().y / max).clamp(0., 1.);
        let top = (viewport - thumb) * progress;
        Some(
            div()
                .absolute()
                .top(top)
                .right(px(3.))
                .w(px(6.))
                .h(thumb)
                .rounded_full()
                .bg(cx.theme().scrollbar_thumb)
                .into_any_element(),
        )
    }
}

/// Commands that make no sense in Settings are swallowed so they don't act
/// on the workspace behind a Settings tab (spec 34 §2). Tab, pane, palette
/// and help commands pass through.
fn swallow_file_commands(element: Stateful<Div>) -> Stateful<Div> {
    fn eat<A: Action>(element: Stateful<Div>) -> Stateful<Div> {
        element.on_action(|_: &A, _, _| {})
    }
    let element = eat::<nav::Open>(element);
    let element = eat::<nav::GoToParent>(element);
    let element = eat::<nav::GoBack>(element);
    let element = eat::<nav::GoForward>(element);
    let element = eat::<nav::GoToFolder>(element);
    let element = eat::<nav::GoHome>(element);
    let element = eat::<nav::GoDesktop>(element);
    let element = eat::<nav::GoDownloads>(element);
    let element = eat::<nav::GoDocuments>(element);
    let element = eat::<nav::GoApplications>(element);
    let element = eat::<nav::GoComputer>(element);
    let element = eat::<nav::GoRecents>(element);
    let element = eat::<nav::GoTrash>(element);
    let element = eat::<nav::GoDiskUsage>(element);
    let element = eat::<nav::GoDuplicates>(element);
    let element = eat::<nav::Refresh>(element);
    let element = eat::<sel::SelectAll>(element);
    let element = eat::<file_ops::Rename>(element);
    let element = eat::<file_ops::EmptyTrash>(element);
    let element = eat::<view::ViewAsList>(element);
    let element = eat::<view::ViewAsIcons>(element);
    let element = eat::<view::ViewAsColumns>(element);
    let element = eat::<view::ViewAsGallery>(element);
    let element = eat::<view::ToggleHiddenFiles>(element);
    eat::<view::ToggleSidebar>(element)
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle());
        devtools::run_if_requested(cx);
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(&self.focus_handle, window, |this, _, cx| {
                this.cancel_capture(cx)
            }));
        }
        let theme = cx.theme().clone();
        let blocks: Vec<AnyElement> = match self.page {
            _ if !self.query.trim().is_empty() => search::render(self, cx),
            Page::General => general::render(self, window, cx),
            Page::Keybinds => keybinds::render(self, window, cx),
            Page::Customization => customization::render(self, window, cx),
        };
        let scrollbar = self.render_scrollbar(cx);

        let root = div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(px(13.))
            .on_action(
                cx.listener(|this, _: &crate::actions::tabs::CloseTab, window, cx| {
                    if this.in_window {
                        window.remove_window();
                    } else {
                        cx.propagate();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &app::Minimize, window, cx| {
                if this.in_window {
                    window.minimize_window();
                } else {
                    cx.propagate();
                }
            }))
            .child(self.render_rail(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .id("settings-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .p(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .children(blocks),
                    )
                    .children(scrollbar),
            )
            .children(self.render_modal(cx));
        swallow_file_commands(root.relative())
    }
}
