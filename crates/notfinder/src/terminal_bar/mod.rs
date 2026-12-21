//! The terminal bar (docs/specs/16-terminal-mode.md): an optional command
//! line at the very bottom of the window, working in the active pane's
//! folder. `cd` navigates the pane, `clear` empties the scrollback, Tab
//! completes, anything else runs through `sh -l -c` in the background
//! (⌃C or Esc cancels it). Return while a command runs does nothing.
//!
//! Files: `command.rs` (parsing, `cd` paths, scrollback), `complete.rs`
//! (Tab completion), `run.rs` (running and cancelling commands).
//!
//! Turned on with the "Terminal mode" preference (`prefs.terminal`); the
//! workspace draws it under the status bar and acts on [`TerminalEvent`]s.

mod command;
mod complete;
mod run;

pub use command::normalize as normalize_path;

use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, App, Context, Entity, EventEmitter, Focusable, IntoElement, KeyDownEvent,
    MouseButton, Render, ScrollHandle, SharedString, Subscription, Task, Window,
};

use crate::pane::TabLocation;
use crate::theme::ActiveTheme;
use crate::ui::{TextInput, TextInputEvent};
use command::{Command, Scrollback};

const SCROLLBACK_HEIGHT: f32 = 140.0;
const PLACEHOLDER: &str = "Type a command · cd changes the folder · Tab completes";

pub enum TerminalEvent {
    /// Navigate the active pane to this folder.
    Cd(PathBuf),
    /// A command finished: re-list the active pane.
    Finished,
    /// Esc: give the keyboard back to the pane.
    Blur,
}

/// Whether the terminal bar is shown.
pub fn is_enabled(cx: &App) -> bool {
    crate::prefs::prefs(cx).terminal.enabled
}

pub struct TerminalBar {
    input: Entity<TextInput>,
    location: TabLocation,
    scrollback: Scrollback,
    scroll: ScrollHandle,
    running: Option<(run::Cancel, Task<()>)>,
    completion: Option<Task<()>>,
    /// Commands run in this session, for ↑ / ↓.
    history: Vec<String>,
    history_pos: Option<usize>,
    _subscription: Subscription,
}

impl EventEmitter<TerminalEvent> for TerminalBar {}

impl TerminalBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).with_placeholder(PLACEHOLDER));
        let subscription =
            cx.subscribe(&input, |this, _, event: &TextInputEvent, cx| match event {
                TextInputEvent::Submit => this.submit(cx),
                TextInputEvent::Cancel => {
                    if this.running.is_some() {
                        this.cancel(cx);
                    } else {
                        cx.emit(TerminalEvent::Blur);
                    }
                }
                TextInputEvent::Changed => {}
            });
        TerminalBar {
            input,
            location: TabLocation::local(nf_core::places::home_dir()),
            scrollback: Scrollback::default(),
            scroll: ScrollHandle::new(),
            running: None,
            completion: None,
            history: Vec::new(),
            history_pos: None,
            _subscription: subscription,
        }
    }

    /// Follow the active pane's active tab.
    pub fn set_location(&mut self, location: TabLocation, cx: &mut Context<Self>) {
        if self.location != location {
            self.location = location;
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &App) {
        window.focus(&self.input.focus_handle(cx));
    }

    fn push(&mut self, line: impl Into<String>, cx: &mut Context<Self>) {
        self.scrollback.push(line);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn folder_name(&self, cx: &App) -> String {
        self.location.title(&crate::sidebar::boot_volume_name(cx))
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        // One command at a time: Return while one runs does nothing.
        if self.running.is_some() {
            return;
        }
        let text = self.input.read(cx).text().trim().to_string();
        let Some(command) = command::parse(&text) else {
            return;
        };
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.history.retain(|h| h != &text);
        self.history.push(text.clone());
        self.history_pos = None;
        let name = self.folder_name(cx);
        self.push(format!("{name} ❯ {text}"), cx);
        let Some(cwd) = self.location.local_path().map(|p| p.to_path_buf()) else {
            self.push("Terminal mode only works in folders on this Mac.", cx);
            return;
        };
        match command {
            Command::Clear => {
                self.scrollback.clear();
                cx.notify();
            }
            Command::Cd(arg) => {
                let arg = arg.unwrap_or_default();
                let target = command::resolve_cd(&arg, &cwd, &nf_core::places::home_dir());
                let check = target.clone();
                let is_dir = cx
                    .background_executor()
                    .spawn(async move { check.is_dir() });
                cx.spawn(async move |this, cx| {
                    let is_dir = is_dir.await;
                    this.update(cx, |this, cx| {
                        if is_dir {
                            cx.emit(TerminalEvent::Cd(target));
                        } else {
                            this.push(format!("cd: no such directory: {arg}"), cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Command::Shell(line) => self.run(line, cwd, cx),
        }
    }

    fn run(&mut self, line: String, cwd: PathBuf, cx: &mut Context<Self>) {
        let cancel = run::Cancel::default();
        let handle = cancel.clone();
        let job = cx
            .background_executor()
            .spawn(async move { run::run(&line, &cwd, &handle) });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.running = None;
                match result {
                    Ok(output) => {
                        this.scrollback.push_text(&output.stdout);
                        this.scrollback.push_text(&output.stderr);
                        if output.cancelled {
                            this.scrollback.push("^C");
                        }
                    }
                    Err(e) => this.scrollback.push(format!("error: {e}")),
                }
                this.scroll.scroll_to_bottom();
                cx.emit(TerminalEvent::Finished);
                cx.notify();
            })
            .ok();
        });
        self.running = Some((cancel, task));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some((cancel, _)) = &self.running {
            cancel.cancel();
            cx.notify();
        }
    }

    /// Tab: complete the last word (off the main thread).
    fn complete(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.location.local_path() else {
            return;
        };
        let text = self.input.read(cx).text().to_string();
        let request = complete::request(&text, cwd, &nf_core::places::home_dir());
        let folder = request.folder.clone();
        let entries = cx
            .background_executor()
            .spawn(async move { complete::list_folder(&folder) });
        self.completion = Some(cx.spawn(async move |this, cx| {
            let entries = entries.await;
            this.update(cx, |this, cx| {
                if this.input.read(cx).text() != text {
                    return; // Typed on meanwhile.
                }
                let Some(completion) = complete::complete(&request, &entries) else {
                    return;
                };
                if completion.input != text {
                    this.input
                        .update(cx, |input, cx| input.set_text(completion.input, cx));
                }
                if let Some(listing) = completion.listing {
                    this.push(listing, cx);
                }
            })
            .ok();
        }));
    }

    /// ↑ / ↓: earlier commands of this session.
    fn recall(&mut self, older: bool, cx: &mut Context<Self>) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() - 1;
        let pos = match (self.history_pos, older) {
            (None, true) => Some(last),
            (None, false) => None,
            (Some(p), true) => Some(p.saturating_sub(1)),
            (Some(p), false) if p >= last => None,
            (Some(p), false) => Some(p + 1),
        };
        self.history_pos = pos;
        let text = pos.map(|p| self.history[p].clone()).unwrap_or_default();
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let mods = keystroke.modifiers;
        let plain = !mods.platform && !mods.control && !mods.alt && !mods.shift;
        match keystroke.key.as_str() {
            "tab" if plain => self.complete(cx),
            "up" if plain => self.recall(true, cx),
            "down" if plain => self.recall(false, cx),
            "c" if mods.control && !mods.platform => self.cancel(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for TerminalBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let focused = self.input.focus_handle(cx).contains_focused(window, cx);
        let show_history = crate::prefs::prefs(cx).terminal.history && !self.scrollback.is_empty();
        let prompt: SharedString = format!("{} ❯", self.folder_name(cx)).into();
        let scrollback = show_history.then(|| {
            div()
                .id("terminal-scrollback")
                .max_h(px(SCROLLBACK_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .px(px(12.))
                .py(px(4.))
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .children(
                    self.scrollback
                        .lines()
                        .map(|line| div().whitespace_nowrap().child(line.to_string())),
                )
        });
        div()
            .id("terminal-bar")
            .key_context("TerminalBar")
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .font_family("Menlo")
            .border_t_1()
            .border_color(if focused { theme.accent } else { theme.border })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus(window, cx)),
            )
            .on_key_down(cx.listener(Self::on_key_down))
            .children(scrollback)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .when(show_history, |d| d.border_t_1().border_color(theme.border))
                    .text_size(px(12.))
                    .child(div().flex_none().text_color(theme.accent).child(prompt))
                    .child(self.input.clone())
                    .when(self.running.is_some(), |d| {
                        d.child(div().flex_none().text_color(theme.text_dim).child(format!(
                            "running… {} stops",
                            crate::keymap::keystroke::in_prose("ctrl-c")
                        )))
                    }),
            )
    }
}
