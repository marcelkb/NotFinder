//! Sync Now (spec 23): ask the provider to sync a folder (starting its app
//! if needed), then watch the folder once a second until it settles, stays
//! quiet, or the 5-minute cap is reached; reload it and say what happened.
//! Leaving the folder or starting another Sync Now ends the watch.

use std::path::PathBuf;
use std::time::Duration;

use crate::platform::cloud_helper::{self, HelperCommand};
use gpui::Context;

use super::watch::{count_changes, snapshot, Outcome, SyncWatch};
use crate::pane::TabLocation;
use crate::workspace::Workspace;

const TICK: Duration = Duration::from_secs(1);
/// The helper waits up to ~15 s for an app launch and ~15 s for the folder.
const SYNC_DEADLINE: Duration = Duration::from_secs(60);
const STATUS_DEADLINE: Duration = Duration::from_secs(30);

/// The provider name for a cloud folder ("iCloud Drive", "Dropbox", ...).
pub fn provider(path: &std::path::Path) -> Option<String> {
    nf_core::cloud::cloud_root(path, &nf_core::places::home_dir()).map(|root| root.provider)
}

/// The final notice for a finished watch.
pub fn outcome_message(outcome: Outcome, provider: &str) -> String {
    match outcome {
        Outcome::UpToDate => format!("Up to date with {provider}."),
        Outcome::Synced(1) => format!("Synced 1 change from {provider} — folder updated."),
        Outcome::Synced(n) => format!("Synced {n} changes from {provider} — folder updated."),
        Outcome::StillSyncing => format!(
            "{provider} is still syncing in the background; the folder shows what has arrived so far."
        ),
    }
}

/// The notice while the watch runs.
pub fn progress_message(provider: &str, busy: u32, changes: usize) -> String {
    match (busy, changes) {
        (0, 0) => format!("Syncing changes with {provider}…"),
        (0, n) => format!("Syncing changes with {provider}… {n} so far"),
        (1, _) => format!("Syncing changes with {provider}… 1 item transferring"),
        (n, _) => format!("Syncing changes with {provider}… {n} items transferring"),
    }
}

/// Start a Sync Now watch on `folder` (a cloud folder shown in the active
/// tab). Without the helper it just reloads the folder.
pub fn start(folder: PathBuf, ws: &mut Workspace, cx: &mut Context<Workspace>) {
    let (Some(helper), Some(provider)) = (super::helper(cx), provider(&folder)) else {
        ws.active_tab(cx).update(cx, |tab, cx| tab.refresh(cx));
        return;
    };
    let generation = super::next_sync_generation(cx);
    let location = TabLocation::Local(folder.clone());
    let notice = crate::notices::show_sticky(cx, progress_message(&provider, 0, 0));
    cx.spawn(async move |ws, cx| {
        let dir = folder.clone();
        let baseline = cx
            .background_executor()
            .spawn(async move { snapshot(&dir) })
            .await;
        let (h, dir) = (helper.clone(), folder.clone());
        let reply = cx
            .background_executor()
            .spawn(async move { cloud_helper::run(&h, HelperCommand::Sync, &dir, SYNC_DEADLINE) })
            .await;
        let launched = match reply {
            Ok(reply) => cloud_helper::parse_launched(&reply),
            Err(reason) => {
                cx.update(|cx| {
                    if super::is_current_sync(cx, generation) {
                        crate::notices::clear(cx, notice);
                        crate::notices::show_error(cx, reason);
                    }
                })
                .ok();
                return;
            }
        };
        if let Some(app) = &launched {
            let message = format!("Started {app} — syncing changes…");
            cx.update(|cx| crate::notices::update_sticky(cx, notice, message))
                .ok();
        }
        let mut watch = SyncWatch::new(launched.is_some());
        let mut last = baseline.clone();
        loop {
            cx.background_executor().timer(TICK).await;
            let still_here = ws
                .update(cx, |ws, cx| {
                    super::is_current_sync(cx, generation)
                        && ws.active_tab(cx).read(cx).location() == &location
                })
                .unwrap_or(false);
            if !still_here {
                cx.update(|cx| {
                    if super::is_current_sync(cx, generation) {
                        crate::notices::clear(cx, notice);
                    }
                })
                .ok();
                return;
            }
            let (h, dir) = (helper.clone(), folder.clone());
            let (now, busy) = cx
                .background_executor()
                .spawn(async move {
                    let busy = cloud_helper::run(&h, HelperCommand::Status, &dir, STATUS_DEADLINE)
                        .map(|reply| cloud_helper::parse_busy_count(&reply))
                        .unwrap_or(0);
                    (snapshot(&dir), busy)
                })
                .await;
            let changed_now = now != last;
            let changes = count_changes(&baseline, &now);
            last = now;
            match watch.tick(TICK, changes, changed_now, busy) {
                Some(outcome) => {
                    let message = outcome_message(outcome, &provider);
                    ws.update(cx, |ws, cx| {
                        crate::notices::show(cx, message);
                        let tab = ws.active_tab(cx);
                        if tab.read(cx).location() == &location {
                            tab.update(cx, |tab, cx| tab.refresh(cx));
                        }
                    })
                    .ok();
                    return;
                }
                None if changed_now || busy > 0 => {
                    let message = progress_message(&provider, busy, watch.changes());
                    cx.update(|cx| crate::notices::update_sticky(cx, notice, message))
                        .ok();
                }
                None => {}
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        assert_eq!(
            outcome_message(Outcome::UpToDate, "Dropbox"),
            "Up to date with Dropbox."
        );
        assert_eq!(
            outcome_message(Outcome::Synced(3), "iCloud Drive"),
            "Synced 3 changes from iCloud Drive — folder updated."
        );
        assert_eq!(
            progress_message("Box", 2, 0),
            "Syncing changes with Box… 2 items transferring"
        );
        assert_eq!(
            progress_message("Box", 0, 4),
            "Syncing changes with Box… 4 so far"
        );
    }
}
