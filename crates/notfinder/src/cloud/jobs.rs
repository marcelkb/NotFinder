//! Download Now / Download Contents and Free Up Space (spec 23): collect
//! the files to act on (at most 2,000 to download, 5,000 to evict), mark
//! them all as working (amber badge), run the helper for one file at a
//! time in the background (each badge clears as soon as its request is
//! done), report failures in the error toast, and reload the pane if it
//! still shows the same folder.

use std::path::PathBuf;

use crate::platform::cloud_helper::{HelperCommand, REQUEST_DEADLINE};
use gpui::Context;
use nf_core::cloud::{Collect, MAX_DOWNLOAD_FILES, MAX_EVICT_FILES};

use crate::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Download,
    Evict,
}

pub fn start(kind: JobKind, target: PathBuf, ws: &mut Workspace, cx: &mut Context<Workspace>) {
    let Some(helper) = super::helper(cx) else {
        return;
    };
    let shown = ws.active_tab(cx).read(cx).location().clone();
    let (collect, cap, command) = match kind {
        JobKind::Download => (
            Collect::OnlineOnly,
            MAX_DOWNLOAD_FILES,
            HelperCommand::Download,
        ),
        JobKind::Evict => (Collect::Downloaded, MAX_EVICT_FILES, HelperCommand::Evict),
    };
    cx.spawn(async move |ws, cx| {
        let root = target.clone();
        let files = cx
            .background_executor()
            .spawn(async move { nf_core::cloud::collect_files(&root, collect, cap) })
            .await;
        if files.is_empty() {
            let name = nf_core::entry::display_name(&target);
            let message = match kind {
                JobKind::Download => format!("Everything in “{name}” is already downloaded"),
                JobKind::Evict => format!("Nothing in “{name}” is downloaded"),
            };
            cx.update(|cx| crate::notices::show(cx, message)).ok();
            return;
        }
        cx.update(|cx| super::set_busy(cx, &files, true)).ok();
        let mut failures: Vec<(String, String)> = Vec::new();
        for file in &files {
            let (helper, path) = (helper.clone(), file.clone());
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::platform::cloud_helper::run(&helper, command, &path, REQUEST_DEADLINE)
                })
                .await;
            if let Err(reason) = result {
                failures.push((nf_core::entry::display_name(file), reason));
            }
            if cx
                .update(|cx| super::set_busy(cx, std::slice::from_ref(file), false))
                .is_err()
            {
                return;
            }
        }
        let message = match kind {
            JobKind::Download => download_failure_message(&failures),
            JobKind::Evict => failures
                .last()
                .map(|(name, reason)| format!("Couldn't free up space for “{name}”: {reason}")),
        };
        ws.update(cx, |ws, cx| {
            if let Some(message) = message {
                crate::notices::show_error(cx, message);
            }
            let tab = ws.active_tab(cx);
            if tab.read(cx).location() == &shown {
                tab.update(cx, |tab, cx| tab.refresh(cx));
            }
        })
        .ok();
    })
    .detach();
}

/// The error toast text for failed downloads (spec 23): one file names
/// it, several give the count and one example.
pub fn download_failure_message(failures: &[(String, String)]) -> Option<String> {
    match failures {
        [] => None,
        [(name, reason)] => Some(format!("Couldn't download “{name}”: {reason}")),
        [(name, reason), ..] => Some(format!(
            "Couldn't download {} files (e.g. “{name}”: {reason})",
            failures.len()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_messages() {
        assert_eq!(download_failure_message(&[]), None);
        let one = [("a.pdf".to_string(), "timed out".to_string())];
        assert_eq!(
            download_failure_message(&one).unwrap(),
            "Couldn't download “a.pdf”: timed out"
        );
        let two = [
            ("a.pdf".to_string(), "offline".to_string()),
            ("b.pdf".to_string(), "offline".to_string()),
        ];
        assert_eq!(
            download_failure_message(&two).unwrap(),
            "Couldn't download 2 files (e.g. “a.pdf”: offline)"
        );
    }
}
