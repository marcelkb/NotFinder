//! File operations in the app (spec 20): background jobs with the
//! progress panel, the window-wide undo/redo journal, the pending cut,
//! and the glue between `nf_core::ops` and the UI.
//!
//! * `jobs.rs` — running work in the background as a job; the panel.
//! * `clipboard.rs` — Copy / Cut / the "✂ N items to move" pill.
//! * `history.rs` — Undo / Redo.
//! * `messages.rs` — labels and notices (pure, tested).
//!
//! The commands themselves are handled in `workspace/file_ops.rs`, which
//! knows the panes; this module holds the state they share.

mod clipboard;
pub mod history;
pub mod jobs;
pub mod messages;

use gpui::{App, AppContext, Entity, Global, Task};
use nf_core::ops::Journal;

pub use clipboard::CutState;
pub use jobs::{jobs_panel, run_job};

/// The shared file-operation state of the app.
#[derive(Default)]
pub struct Ops {
    pub journal: Journal,
    jobs: Vec<jobs::Job>,
    next_job: u64,
    cut: Option<CutState>,
    cut_watch: Option<Task<()>>,
    ticker: Option<Task<()>>,
    panel: Option<Entity<jobs::JobsPanel>>,
}

struct OpsGlobal(Entity<Ops>);

impl Global for OpsGlobal {}

/// The shared state, created on first use.
pub fn ops(cx: &mut App) -> Entity<Ops> {
    if let Some(global) = cx.try_global::<OpsGlobal>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| Ops::default());
    cx.set_global(OpsGlobal(entity.clone()));
    entity
}

/// The window's native content view (for drags and the share picker).
pub fn ns_view(window: &gpui::Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr()),
        _ => None,
    }
}

/// The Trash for `nf_core::ops`: NSFileManager's trash, which also says
/// where each item landed (for undo).
pub struct SystemTrash;

impl nf_core::ops::Trash for SystemTrash {
    fn trash(&self, path: &std::path::Path) -> std::io::Result<Option<std::path::PathBuf>> {
        crate::platform::files::trash_item(path)
    }
}
