//! Moving files between the Mac and servers or phones, as background jobs
//! with progress notices (spec 41 §5 "Upload" / "Download", §6, §7).
//!
//! This is the API the paste and drag & drop code calls:
//!
//! * [`plan`] decides what a paste or drop of remote or Mac items onto a
//!   destination does (download, upload, or a refusal with a notice).
//! * [`download`] copies remote items into a Mac folder, folders
//!   recursively, under keep-both names ("photo 2.jpg"); nothing is
//!   replaced.
//! * [`upload`] copies Mac files and folders into a remote folder; a name
//!   that is already taken stops the upload with an error naming it.
//! * [`refuse_cut`] / [`refuse_remote_to_remote`]: the notices for what
//!   isn't supported.
//!
//! Both jobs run off the main thread, show a sticky progress notice with
//! the running byte total, end with a notice (or the error toast on
//! failure), and resolve to what was placed so the caller can reload,
//! select or open it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Task};
use nf_core::format::format_size;
use nf_core::vfs::{Vfs, VfsKind};

use crate::pane::location::RemoteLocation;
use crate::pane::TabLocation;

/// How often the progress notice is updated.
const PROGRESS_EVERY: Duration = Duration::from_millis(400);

/// Items picked in a server or phone tab.
#[derive(Clone)]
pub struct RemoteItems {
    pub vfs: Arc<dyn Vfs>,
    /// Absolute paths inside the remote.
    pub paths: Vec<String>,
}

/// What a paste or a drop does (spec 41 §6 table, §7).
#[allow(dead_code)] // phase 2: paste and drag & drop
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Remote items into a Mac folder.
    Download,
    /// Mac files into a remote folder.
    Upload,
    /// Mac files into a Mac folder: the normal file operations.
    MacToMac,
    /// Remote items into a remote folder (also the same phone or server).
    RefuseRemoteToRemote,
    /// Into a phone's storage list, where nothing can be created.
    RefusePhoneRoot,
}

/// What to do with items from a remote (`from_remote`) or the Mac, dropped
/// or pasted onto `dest`.
#[allow(dead_code)] // phase 2: paste and drag & drop
pub fn plan(from_remote: bool, dest: &TabLocation) -> Plan {
    match (from_remote, dest) {
        (true, TabLocation::Remote(_)) => Plan::RefuseRemoteToRemote,
        (true, _) => Plan::Download,
        (false, TabLocation::Remote(remote)) if is_phone_root(remote) => Plan::RefusePhoneRoot,
        (false, TabLocation::Remote(_)) => Plan::Upload,
        (false, _) => Plan::MacToMac,
    }
}

pub fn is_phone_root(remote: &RemoteLocation) -> bool {
    remote.vfs.kind() == VfsKind::Phone && nf_core::vfs::file_name(&remote.path).is_empty()
}

/// ⌘X (or a move) in a server or phone tab.
#[allow(dead_code)] // phase 2: paste and drag & drop
pub fn refuse_cut(cx: &mut App) {
    crate::notices::show(
        cx,
        "Cut isn\u{2019}t supported on a server or phone. Copy instead, paste into a Mac folder, then delete.",
    );
}

/// Remote items pasted or dropped onto a server or phone.
#[allow(dead_code)] // phase 2: paste and drag & drop
pub fn refuse_remote_to_remote(cx: &mut App) {
    crate::notices::show(
        cx,
        "Paste or drop these items in a Mac folder. Copying between phones and servers isn\u{2019}t supported.",
    );
}

/// The message for creating or uploading at a phone's storage list.
pub const PHONE_ROOT: &str = "Open one of the phone\u{2019}s storages first.";

/// Download `items` into the Mac folder `local_dir`. Resolves to the local
/// paths placed (the items before a failure, if one stopped the job).
pub fn download(items: RemoteItems, local_dir: PathBuf, cx: &mut App) -> Task<Vec<PathBuf>> {
    let count = items.paths.len();
    let first = items
        .paths
        .first()
        .map(|p| nf_core::vfs::file_name(p).to_string())
        .unwrap_or_default();
    let what = describe(count, &first);
    let folder = nf_core::entry::display_name(&local_dir);
    let place = items.vfs.display_name();
    let bytes = Arc::new(AtomicU64::new(0));
    let counter = bytes.clone();
    let job = cx.background_executor().spawn(async move {
        let mut placed = Vec::new();
        let mut done_before = 0u64;
        for path in &items.paths {
            let progress = |n: u64| counter.store(done_before + n, Ordering::Relaxed);
            match nf_remote::transfer::download_keep_both(&*items.vfs, path, &local_dir, &progress)
            {
                Ok(local) => {
                    done_before = counter.load(Ordering::Relaxed);
                    placed.push(local);
                }
                Err(e) => return (placed, Some(e)),
            }
        }
        (placed, None)
    });
    let label = format!("Downloading {what} from \u{201c}{place}\u{201d}");
    run_job(
        job,
        bytes,
        label,
        cx,
        move |cx, placed: &Vec<PathBuf>, error| match error {
            None => {
                crate::notices::show(cx, format!("Downloaded {what} to \u{201c}{folder}\u{201d}"))
            }
            Some(e) => {
                let done = if placed.is_empty() {
                    String::new()
                } else {
                    format!(" ({} of {count} done)", placed.len())
                };
                super::errors::show_text(
                    cx,
                    format!("Download failed{done}: {}", super::errors::message(e)),
                );
            }
        },
    )
}

/// Upload Mac files and folders into the remote folder `dest`. Resolves to
/// the remote paths created.
#[allow(dead_code)] // phase 2: paste and drag & drop
pub fn upload(local_paths: Vec<PathBuf>, dest: RemoteLocation, cx: &mut App) -> Task<Vec<String>> {
    if is_phone_root(&dest) {
        crate::notices::show(cx, PHONE_ROOT);
        return Task::ready(Vec::new());
    }
    let count = local_paths.len();
    let first = local_paths
        .first()
        .map(|p| nf_core::entry::display_name(p))
        .unwrap_or_default();
    let what = describe(count, &first);
    let place = dest.vfs.display_name();
    let bytes = Arc::new(AtomicU64::new(0));
    let counter = bytes.clone();
    let job = cx.background_executor().spawn(async move {
        let mut placed = Vec::new();
        let mut done_before = 0u64;
        for local in &local_paths {
            let progress = |n: u64| counter.store(done_before + n, Ordering::Relaxed);
            match dest.vfs.upload(local, &dest.path, &progress) {
                Ok(remote) => {
                    done_before = counter.load(Ordering::Relaxed);
                    placed.push(remote);
                }
                Err(e) => return (placed, Some(e)),
            }
        }
        (placed, None)
    });
    let label = format!("Uploading {what} to \u{201c}{place}\u{201d}");
    run_job(job, bytes, label, cx, move |cx, _, error| match error {
        None => {
            super::errors::clear(cx);
            crate::notices::show(cx, format!("Uploaded {what} to \u{201c}{place}\u{201d}"));
        }
        Some(e) => {
            super::errors::show_text(cx, format!("Upload failed: {}", super::errors::message(e)))
        }
    })
}

/// Download one remote file into ~/Downloads (keep-both name) and open it
/// with its default app (spec 24 "Open a file").
pub fn download_and_open(items: RemoteItems, cx: &mut App) {
    let task = download(items, downloads_dir(), cx);
    cx.spawn(async move |cx| {
        let placed = task.await;
        let open = cx.background_executor().spawn(async move {
            for path in placed {
                crate::platform::open_path(&path)?;
            }
            anyhow::Ok(())
        });
        if let Err(e) = open.await {
            cx.update(|cx| crate::notices::show_error(cx, e.to_string()))
                .ok();
        }
    })
    .detach();
}

pub fn downloads_dir() -> PathBuf {
    nf_core::places::StandardPlace::Downloads
        .path()
        .unwrap_or_else(nf_core::places::home_dir)
}

/// "“photo.jpg”" or "3 items".
fn describe(count: usize, first: &str) -> String {
    if count == 1 {
        format!("\u{201c}{first}\u{201d}")
    } else {
        format!("{count} items")
    }
}

/// Run `job`, showing `label` with the running byte total as a sticky
/// notice while it runs, then `finish` with its outcome.
fn run_job<T: Send + 'static>(
    job: Task<(T, Option<std::io::Error>)>,
    bytes: Arc<AtomicU64>,
    label: String,
    cx: &mut App,
    finish: impl FnOnce(&mut App, &T, Option<&std::io::Error>) + 'static,
) -> Task<T> {
    let notice = crate::notices::show_sticky(cx, format!("{label}\u{2026}"));
    let ticker_bytes = bytes.clone();
    let ticker_label = label.clone();
    let ticker = cx.spawn(async move |cx| loop {
        cx.background_executor().timer(PROGRESS_EVERY).await;
        let n = ticker_bytes.load(Ordering::Relaxed);
        let text = format!("{ticker_label}\u{2026} {}", format_size(n));
        if cx
            .update(|cx| crate::notices::update_sticky(cx, notice, text))
            .is_err()
        {
            break;
        }
    });
    cx.spawn(async move |cx| {
        let (result, error) = job.await;
        drop(ticker);
        if let Some(e) = &error {
            log::warn!("{label} failed: {e}");
        }
        cx.update(|cx| {
            // A failure ends in the error toast, not a notice: take the
            // progress notice down so it doesn't linger.
            if error.is_some() {
                crate::notices::clear(cx, notice);
            }
            finish(cx, &result, error.as_ref())
        })
        .ok();
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::connect::Connecting;

    fn remote(path: &str) -> TabLocation {
        let server = nf_remote::ServerConfig::new("h", "", None);
        TabLocation::Remote(RemoteLocation {
            vfs: Arc::new(Connecting::new(&server)),
            path: path.into(),
        })
    }

    #[test]
    fn paste_and_drop_plans() {
        let mac = TabLocation::local("/Users/me");
        assert_eq!(plan(true, &mac), Plan::Download);
        assert_eq!(plan(false, &mac), Plan::MacToMac);
        assert_eq!(plan(false, &remote("/srv")), Plan::Upload);
        assert_eq!(plan(true, &remote("/srv")), Plan::RefuseRemoteToRemote);
        // A server's root is a folder like any other.
        assert_eq!(plan(false, &remote("/")), Plan::Upload);
    }

    #[test]
    fn descriptions() {
        assert_eq!(describe(1, "a.jpg"), "\u{201c}a.jpg\u{201d}");
        assert_eq!(describe(4, "a.jpg"), "4 items");
    }
}
