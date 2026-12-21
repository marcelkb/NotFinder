//! Commands that create items beside their targets (spec 20): Make
//! Alias, Make Symlink, Compress, Extract Here, and opening an archive
//! (spec 12). Each runs as a job, records what it made for undo (undo
//! trashes it if unchanged), reports failures and selects the new items.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{Context, WeakEntity};
use nf_core::ops::create;
use nf_core::ops::journal::{items, new_label};
use nf_core::ops::{naming, sys, Record};

use super::Workspace;
use crate::ops::{history, messages, run_job};
use crate::pane::tab::Tab;
use crate::pane::TabLocation;

/// How long after an archive was opened another open of it is taken for
/// the same gesture (the third click of a triple-click, key repeat).
const REPEAT_GUARD: Duration = Duration::from_secs(1);

/// Archives being opened (spec 12): another open of the same archive
/// while it is being extracted, or within [`REPEAT_GUARD`] after, is
/// ignored so it isn't extracted twice. Pure.
#[derive(Default)]
pub(super) struct ArchiveOpens {
    /// `None` while the archive is being opened, then when it finished.
    opens: HashMap<PathBuf, Option<Instant>>,
}

impl ArchiveOpens {
    /// Start opening `archive`; false when this open belongs to one that
    /// is running or just finished.
    fn begin(&mut self, archive: &Path, now: Instant) -> bool {
        self.opens.retain(|_, finished| {
            finished.is_none_or(|t| now.saturating_duration_since(t) < REPEAT_GUARD)
        });
        if self.opens.contains_key(archive) {
            return false;
        }
        self.opens.insert(archive.to_path_buf(), None);
        true
    }

    fn finish(&mut self, archive: &Path, now: Instant) {
        if let Some(finished) = self.opens.get_mut(archive) {
            *finished = Some(now);
        }
    }
}

/// What opening an archive did.
enum ArchiveOpened {
    /// Extracted into this new folder.
    Extracted(PathBuf, Record),
    /// Handed to its default app.
    InApp,
}

impl Workspace {
    /// Run a background step that creates items, record them for undo,
    /// report failures, select what was made.
    fn create_items(
        &mut self,
        label: String,
        work: impl FnOnce() -> (Vec<PathBuf>, Vec<String>) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let ws = cx.entity().downgrade();
        run_job(
            cx,
            label,
            move |_, _| {
                let (made, problems) = work();
                let names: Vec<String> = made
                    .iter()
                    .map(|p| nf_core::entry::display_name(p))
                    .collect();
                let mut record = Record::new(new_label(&names));
                for path in &made {
                    record = record.created(path);
                }
                (made, problems, record)
            },
            move |(made, problems, record), cx| {
                history::record(cx, record);
                if let Some(text) = messages::problems_text(&problems) {
                    crate::notices::show_error(cx, text);
                }
                ws.update(cx, |ws, cx| {
                    ws.select_in_panes(&made, cx);
                    ws.refresh_panes(cx);
                })
                .ok();
            },
        );
    }

    pub(super) fn make_alias(&mut self, target: PathBuf, cx: &mut Context<Self>) {
        let name = nf_core::entry::display_name(&target);
        self.create_items(
            format!("Making an alias of “{name}”"),
            move || match alias_beside(&target) {
                Ok(path) => (vec![path], Vec::new()),
                Err(e) => (
                    Vec::new(),
                    vec![format!("Couldn't make an alias of “{name}”: {e}")],
                ),
            },
            cx,
        );
    }

    pub(super) fn make_symlinks(&mut self, targets: Vec<PathBuf>, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        let other = self.other_pane_folder(cx);
        self.create_items(
            format!(
                "Making {}",
                if targets.len() == 1 {
                    "a symlink".to_string()
                } else {
                    format!("{} symlinks", targets.len())
                }
            ),
            move || {
                let (mut made, mut problems) = (Vec::new(), Vec::new());
                for target in &targets {
                    let result = match &other {
                        Some(dir) => create::symlink_into(target, dir),
                        None => create::symlink_beside(target),
                    };
                    match result {
                        Ok(path) => made.push(path),
                        Err(e) => problems.push(format!(
                            "Couldn't create a symlink to “{}”: {}",
                            nf_core::entry::display_name(target),
                            sys::reason(&e)
                        )),
                    }
                }
                (made, problems)
            },
            cx,
        );
    }

    pub(super) fn compress(&mut self, targets: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(first) = targets.first() else {
            return;
        };
        let what = if targets.len() == 1 {
            format!("“{}”", nf_core::entry::display_name(first))
        } else {
            items(targets.len())
        };
        self.create_items(
            format!("Compressing {what}"),
            move || match nf_core::ops::archive::compress(&targets) {
                Ok(path) => (vec![path], Vec::new()),
                Err(e) => (Vec::new(), vec![format!("Couldn't compress {what}: {e}")]),
            },
            cx,
        );
    }

    pub(super) fn extract(&mut self, archive: PathBuf, cx: &mut Context<Self>) {
        let name = nf_core::entry::display_name(&archive);
        self.create_items(
            format!("Extracting “{name}”"),
            move || match nf_core::ops::archive::extract(&archive) {
                Ok(path) => (vec![path], Vec::new()),
                Err(e) => (Vec::new(), vec![format!("Couldn't extract “{name}”: {e}")]),
            },
            cx,
        );
    }
}

impl Workspace {
    /// Open an archive (spec 12): extract it in place when Archive Utility
    /// would open it, select the new folder, and from Recents or search
    /// results take `origin` (the tab it was opened in) to it. Otherwise
    /// it opens in its default app.
    pub(super) fn open_archive(
        &mut self,
        archive: PathBuf,
        origin: WeakEntity<Tab>,
        cx: &mut Context<Self>,
    ) {
        if !self.archive_opens.begin(&archive, Instant::now()) {
            return;
        }
        let name = nf_core::entry::display_name(&archive);
        let ws = cx.entity().downgrade();
        let work_archive = archive.clone();
        run_job(
            cx,
            format!("Extracting “{name}”"),
            move |_, _| open_archive_blocking(&work_archive),
            move |opened, cx| {
                ws.update(cx, |ws, _| {
                    ws.archive_opens.finish(&archive, Instant::now())
                })
                .ok();
                match opened {
                    Ok(ArchiveOpened::Extracted(folder, record)) => {
                        history::record(cx, record);
                        ws.update(cx, |ws, cx| {
                            ws.reveal_extracted(&folder, &origin, cx);
                            ws.refresh_panes(cx);
                        })
                        .ok();
                    }
                    Ok(ArchiveOpened::InApp) => {}
                    Err(e) => {
                        crate::notices::show_error(cx, format!("Couldn't open “{name}”: {e}"))
                    }
                }
            },
        );
    }

    /// Select a folder just extracted wherever a pane shows its folder;
    /// when none does and `origin` lists no folder (Recents, search
    /// results), take `origin` to it.
    fn reveal_extracted(
        &mut self,
        folder: &Path,
        origin: &WeakEntity<Tab>,
        cx: &mut Context<Self>,
    ) {
        let mut shown = false;
        for pane in self.panes.clone() {
            if let Some(listing) = pane.read(cx).active_listing(cx) {
                shown |= listing.update(cx, |l, cx| l.select_path_when_listed(folder, cx));
            }
        }
        let (false, Some(tab), Some(parent)) = (shown, origin.upgrade(), folder.parent()) else {
            return;
        };
        if tab.read(cx).location().is_folder() {
            return;
        }
        let location = TabLocation::Local(parent.to_path_buf());
        let name = nf_core::entry::display_name(folder);
        tab.update(cx, |tab, cx| tab.navigate(location, Some(name), cx));
    }
}

/// Blocking: extract `archive` beside it when Archive Utility (or no app)
/// would open it; otherwise, or when extracting fails (an encrypted zip,
/// a read-only folder), open it in its default app.
fn open_archive_blocking(archive: &Path) -> Result<ArchiveOpened, String> {
    let app = crate::platform::workspace::default_app(archive);
    if app
        .as_deref()
        .is_none_or(crate::platform::workspace::is_archive_utility)
    {
        match nf_core::ops::archive::extract(archive) {
            Ok(folder) => {
                let record = Record::new(new_label(&[nf_core::entry::display_name(&folder)]))
                    .created(&folder);
                return Ok(ArchiveOpened::Extracted(folder, record));
            }
            Err(e) if app.is_none() => return Err(e),
            Err(e) => log::info!("extracting {archive:?} failed ({e}); opening it in its app"),
        }
    }
    crate::platform::open_path(archive)
        .map(|()| ArchiveOpened::InApp)
        .map_err(|e| e.to_string())
}

/// A Finder alias beside `target`, named "<name> alias" (numbered if
/// taken), written under a staging name and published exclusively.
fn alias_beside(target: &Path) -> Result<PathBuf, String> {
    let dir = target.parent().ok_or("no parent folder")?;
    let name = nf_core::entry::display_name(target);
    let staging = dir.join(naming::staging_name(&format!("{name} alias")));
    crate::platform::files::write_alias(target, &staging).map_err(|e| sys::reason(&e))?;
    let published = create::first_free(naming::suffixed_candidates(&name, "alias"), |candidate| {
        let to = dir.join(candidate);
        sys::rename_excl_any(&staging, &to).map(|()| to)
    });
    if published.is_err() {
        let _ = sys::remove_tree(&staging);
    }
    published.map_err(|e| sys::reason(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_gesture_opens_an_archive_once() {
        let mut opens = ArchiveOpens::default();
        let zip = Path::new("/d/proj.zip");
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(opens.begin(zip, at(0)));
        // The third click of a triple-click, while it is extracted.
        assert!(!opens.begin(zip, at(200)));
        // Another archive is independent.
        assert!(opens.begin(Path::new("/d/other.zip"), at(250)));
        opens.finish(zip, at(300));
        // Key repeat right after it finished.
        assert!(!opens.begin(zip, at(800)));
        // A new double-click later opens it again.
        assert!(opens.begin(zip, at(1500)));
    }
}
