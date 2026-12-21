//! Ejecting a volume (docs/specs/25-volumes.md "Eject", spec 13):
//!
//! 1. every tab showing a folder on the volume goes to the home folder, so
//!    NotFinder itself doesn't keep the volume busy (the active pane stays
//!    active), and the sidebar forgets cached folders on it;
//! 2. a sticky notice says `Ejecting "name"…`;
//! 3. `crate::platform::eject::eject_volume` runs in the background (eject, then
//!    unmount as a fallback);
//! 4. the notice becomes `Ejected "name"` or `Couldn't eject "name": reason`
//!    (auto-hiding), and the volume list is rescanned right away.
//!
//! The workspace calls [`eject`] for `SidebarEvent::Eject`.

use std::path::{Path, PathBuf};

use gpui::{App, Entity};

use super::Sidebar;
use crate::pane::{Pane, TabLocation};

/// Eject the volume mounted at `path`, moving `panes` out of it first.
pub fn eject(
    name: String,
    path: PathBuf,
    panes: &[Entity<Pane>],
    sidebar: &Entity<Sidebar>,
    cx: &mut App,
) {
    leave_volume(panes, &path, cx);
    sidebar.update(cx, |s, cx| s.forget_under(&path, cx));
    crate::notices::show_sticky(cx, format!("Ejecting “{name}”…"));
    let mount = path.clone();
    let task = cx
        .background_executor()
        .spawn(async move { crate::platform::eject::eject_volume(&mount) });
    let sidebar = sidebar.downgrade();
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            match result {
                Ok(()) => crate::notices::show(cx, format!("Ejected “{name}”")),
                Err(reason) => {
                    crate::notices::show(cx, format!("Couldn't eject “{name}”: {reason}"))
                }
            }
            if let Some(sidebar) = sidebar.upgrade() {
                sidebar.update(cx, |s, cx| s.rescan_places(cx));
            }
        })
        .ok();
    })
    .detach();
}

/// Navigate every tab whose local folder is on the volume at `mount` to
/// the home folder.
pub fn leave_volume(panes: &[Entity<Pane>], mount: &Path, cx: &mut App) {
    let home = nf_core::places::home_dir();
    for pane in panes {
        let tabs: Vec<_> = pane.read(cx).tabs().cloned().collect();
        for tab in tabs {
            let inside = tab
                .read(cx)
                .location()
                .local_path()
                .is_some_and(|p| is_inside(p, mount));
            if inside {
                let home = home.clone();
                tab.update(cx, |tab, cx| {
                    tab.navigate(TabLocation::Local(home), None, cx)
                });
            }
        }
    }
}

/// Whether `path` is on the volume mounted at `mount` (never true for the
/// boot volume `/`, which can't be ejected).
pub fn is_inside(path: &Path, mount: &Path) -> bool {
    mount != Path::new("/") && path.starts_with(mount)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_a_volume() {
        let usb = Path::new("/Volumes/USB");
        assert!(is_inside(Path::new("/Volumes/USB"), usb));
        assert!(is_inside(Path::new("/Volumes/USB/a/b"), usb));
        assert!(!is_inside(Path::new("/Volumes/USB Stick"), usb));
        assert!(!is_inside(Path::new("/Users/me"), usb));
        assert!(!is_inside(Path::new("/Users/me"), Path::new("/")));
    }
}
