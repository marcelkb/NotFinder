//! Folders and files handed to NotFinder by macOS: drops on the Dock icon,
//! Open With, `open <folder>` once NotFinder is the folder app (spec 11
//! "Opening folders from outside").
//!
//! A folder opens in a new tab of the active pane (unless the active tab
//! already shows it); a file opens its folder the same way and is then
//! selected. A closed main window is reopened first, and NotFinder comes to
//! the front. URLs that arrive before the window exists wait in the
//! channel until [`listen`] runs.

use std::path::PathBuf;

use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui::App;
use nf_core::package::GoTarget;

use super::Workspace;
use crate::pane::TabLocation;

/// The local path of a `file://` URL (percent-decoded); `None` for other
/// URLs.
pub fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = percent_decode(rest.as_bytes())?;
    let mut path = nf_core::ops::sys::path_from_bytes(bytes);
    if path.as_os_str().len() > 1 && path.as_os_str().as_encoded_bytes().ends_with(b"/") {
        path = PathBuf::from(path.to_string_lossy().trim_end_matches('/'));
    }
    Some(path)
}

fn percent_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            let hex = input.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Handle URL lists from the app delegate. `open_window` opens the main
/// window when none is open.
pub fn listen(mut urls: UnboundedReceiver<Vec<String>>, open_window: fn(&mut App), cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(batch) = urls.next().await {
            let paths: Vec<PathBuf> = batch.iter().filter_map(|u| file_url_to_path(u)).collect();
            if paths.is_empty() {
                continue;
            }
            // Folder, or a file or package (shown selected in its folder,
            // spec 40 F23)? Asked off the main thread.
            let targets = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .filter_map(|path| match nf_core::package::go_target(&path) {
                            GoTarget::Folder(folder) => Some((folder, None)),
                            GoTarget::Reveal { folder, name } => Some((folder, Some(name))),
                            GoTarget::Missing => None,
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            cx.update(|cx| open_targets(targets, open_window, cx)).ok();
        }
    })
    .detach();
}

fn open_targets(targets: Vec<(PathBuf, Option<String>)>, open_window: fn(&mut App), cx: &mut App) {
    if targets.is_empty() {
        return;
    }
    let find = |cx: &App| {
        cx.windows()
            .into_iter()
            .find_map(|w| w.downcast::<Workspace>())
    };
    if find(cx).is_none() {
        open_window(cx);
    }
    let Some(handle) = find(cx) else {
        return;
    };
    handle
        .update(cx, |ws, window, cx| {
            for (folder, reveal) in targets {
                ws.open_in_new_tab(TabLocation::Local(folder), reveal, window, cx);
            }
            window.activate_window();
        })
        .ok();
    cx.activate(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls() {
        assert_eq!(
            file_url_to_path("file:///Users/me/My%20Folder/"),
            Some(PathBuf::from("/Users/me/My Folder"))
        );
        assert_eq!(
            file_url_to_path("file://localhost/tmp/a.txt"),
            Some(PathBuf::from("/tmp/a.txt"))
        );
        assert_eq!(file_url_to_path("file:///"), Some(PathBuf::from("/")));
        assert_eq!(
            file_url_to_path("file:///tmp/caf%C3%A9"),
            Some(PathBuf::from("/tmp/café"))
        );
        assert_eq!(file_url_to_path("https://example.com/x"), None);
        assert_eq!(file_url_to_path("file:///bad%zz"), None);
    }
}
