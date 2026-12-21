//! Favorites (spec 13, spec 40 F25): Disk Usage (F28), Recents (F27), the
//! Trash (F33), then Home and the standard folders, each shown only if it
//! exists and the user hasn't removed it. Right-click: Open, Remove from
//! Favorites. The order is fixed; a re-shown row returns to its place.
//!
//! Home is listed first, as on main before this section was extended (the
//! specs disagree on it; it can be removed like the others).

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use crate::platform::drag::{set_drop_badge, DropBadge};
use gpui::{
    div, prelude::*, AnyElement, App, Context, DragMoveEvent, EventEmitter, ExternalPaths,
    IntoElement, MouseButton, ParentElement, Render, SharedString, Styled, Window,
};
use nf_core::places::StandardPlace;

use super::item::{render_row, Disclosure, RowStyle};
use super::tree::{rows, RowSpec};
use super::{
    emitter, Emit, SectionContext, SidebarEvent, SidebarItem, SidebarSection, SidebarTarget,
};
use crate::actions::file_ops::TrashFiles;
use crate::pane::TabLocation;
use crate::theme::ActiveTheme;
use crate::ui::glyphs::Glyph;

/// The Recents row's id in `sidebar.hidden_favorites` (spec 40 F27). It
/// is not a folder.
pub const RECENTS_ID: &str = "recents";

/// The Disk Usage row's id in `sidebar.hidden_favorites` (spec 40 F28).
/// It comes first, above Recents.
pub const DISK_USAGE_ID: &str = "disk-usage";

/// The Trash row's id in `sidebar.hidden_favorites` (spec 40 F33). It
/// comes below Recents.
pub const TRASH_ID: &str = "trash";

/// The default Favorites in their fixed order, with the stable ids stored
/// in `prefs.json` (`sidebar.hidden_favorites`). Settings › General ›
/// Sidebar lists one "Show <Name> in Favorites" switch per entry.
pub const DEFAULT_FAVORITES: [(&str, StandardPlace); 8] = [
    ("home", StandardPlace::Home),
    ("applications", StandardPlace::Applications),
    ("desktop", StandardPlace::Desktop),
    ("documents", StandardPlace::Documents),
    ("downloads", StandardPlace::Downloads),
    ("pictures", StandardPlace::Pictures),
    ("music", StandardPlace::Music),
    ("movies", StandardPlace::Movies),
];

/// A default favorite for Settings: id, label, path.
pub fn default_favorites() -> Vec<(&'static str, String, PathBuf)> {
    DEFAULT_FAVORITES
        .iter()
        .filter_map(|(id, place)| {
            let path = place.path()?;
            Some((*id, label(*place, &path), path))
        })
        .collect()
}

/// The ids and paths shown, in order, given which exist and which are
/// hidden (pure, see the tests).
pub fn visible_favorites<'a>(
    existing: &'a [(&'static str, PathBuf)],
    hidden: &[String],
) -> Vec<&'a (&'static str, PathBuf)> {
    existing
        .iter()
        .filter(|(id, _)| !hidden.iter().any(|h| h == id))
        .collect()
}

fn label(place: StandardPlace, path: &std::path::Path) -> String {
    match place {
        StandardPlace::Home => nf_core::entry::display_name(path),
        other => other.label().to_string(),
    }
}

pub struct Favorites {
    /// Defaults whose folders exist, in the fixed order.
    existing: Vec<(&'static str, PathBuf)>,
    context: SectionContext,
    /// A file drag is over the Trash row (it shows the move badge).
    over_trash: Rc<Cell<bool>>,
}

impl EventEmitter<SidebarEvent> for Favorites {}

impl Favorites {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let all: Vec<(&'static str, PathBuf)> = DEFAULT_FAVORITES
            .iter()
            .filter_map(|(id, place)| Some((*id, place.path()?)))
            .collect();
        let check = all.clone();
        // Drop folders that don't exist, off the main thread.
        let check = cx
            .background_executor()
            .spawn(async move { check.into_iter().filter(|(_, p)| p.is_dir()).collect() });
        cx.spawn(async move |this, cx| {
            let existing: Vec<_> = check.await;
            this.update(cx, |this, cx| {
                this.existing = existing;
                cx.notify();
            })
            .ok();
        })
        .detach();
        Favorites {
            existing: all,
            context: SectionContext::default(),
            over_trash: Rc::default(),
        }
    }

    fn place(id: &str) -> StandardPlace {
        DEFAULT_FAVORITES
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, p)| *p)
            .unwrap_or(StandardPlace::Home)
    }
}

impl SidebarSection for Favorites {
    fn id(&self) -> &'static str {
        "favorites"
    }

    fn title(&self) -> SharedString {
        "Favorites".into()
    }

    fn set_context(&mut self, context: &SectionContext, cx: &mut Context<Self>) {
        self.context = context.clone();
        cx.notify();
    }

    fn is_visible(&self, cx: &App) -> bool {
        let hidden = &crate::prefs::prefs(cx).sidebar.hidden_favorites;
        !hidden.iter().any(|h| h == RECENTS_ID)
            || !hidden.iter().any(|h| h == DISK_USAGE_ID)
            || !hidden.iter().any(|h| h == TRASH_ID)
            || !visible_favorites(&self.existing, hidden).is_empty()
    }
}

impl Favorites {
    /// The Disk Usage row: a treemap glyph, "Disk Usage", the home
    /// folder's disk usage on click.
    fn disk_usage_row(&self, emit: &Emit, cx: &mut App) -> AnyElement {
        let location = TabLocation::disk_usage(nf_core::places::home_dir());
        let item = SidebarItem {
            id: "fav-disk-usage".into(),
            label: "Disk Usage".into(),
            path: None,
            glyph: None,
            location: location.clone(),
        };
        let style = RowStyle {
            disclosure: if self.context.explorer_tree {
                Disclosure::Spacer
            } else {
                Disclosure::None
            },
            tooltip: Some("What takes up the space on this Mac".into()),
            icon: Some(Glyph::DiskUsage),
            ..RowStyle::default()
        };
        let (click, menu) = (emit.clone(), emit.clone());
        render_row(&item, &self.context, style, cx, move |_, _, cx| {
            click(SidebarEvent::Navigate(location.clone()), cx)
        })
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            cx.stop_propagation();
            menu(
                SidebarEvent::ContextMenu {
                    position: event.position,
                    target: SidebarTarget::DiskUsage,
                },
                cx,
            );
        })
        .into_any_element()
    }

    /// The Recents row: a clock, "Recents", the Recents list on click.
    fn recents_row(&self, emit: &Emit, cx: &mut App) -> AnyElement {
        let item = SidebarItem {
            id: "fav-recents".into(),
            label: "Recents".into(),
            path: None,
            glyph: None,
            location: TabLocation::Recents,
        };
        let style = RowStyle {
            disclosure: if self.context.explorer_tree {
                Disclosure::Spacer
            } else {
                Disclosure::None
            },
            tooltip: Some("Files you opened lately".into()),
            icon: Some(Glyph::Clock),
            ..RowStyle::default()
        };
        let (click, menu) = (emit.clone(), emit.clone());
        render_row(&item, &self.context, style, cx, move |_, _, cx| {
            click(SidebarEvent::Navigate(TabLocation::Recents), cx)
        })
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            cx.stop_propagation();
            menu(
                SidebarEvent::ContextMenu {
                    position: event.position,
                    target: SidebarTarget::Recents,
                },
                cx,
            );
        })
        .into_any_element()
    }
}

impl Favorites {
    /// The Trash row: opens the Trash on click; files dropped on it go to
    /// the Trash.
    fn trash_row(&self, emit: &Emit, cx: &mut App) -> AnyElement {
        let item = SidebarItem {
            id: "fav-trash".into(),
            label: nf_core::trash::TRASH_LABEL.into(),
            path: None,
            glyph: None,
            location: TabLocation::Trash,
        };
        let style = RowStyle {
            disclosure: if self.context.explorer_tree {
                Disclosure::Spacer
            } else {
                Disclosure::None
            },
            tooltip: Some("Deleted files, until you empty the Trash".into()),
            icon: Some(Glyph::Trash),
            ..RowStyle::default()
        };
        let tint = cx.theme().accent.opacity(0.2);
        let over = self.over_trash.clone();
        let (click, menu) = (emit.clone(), emit.clone());
        render_row(&item, &self.context, style, cx, move |_, _, cx| {
            click(SidebarEvent::Navigate(TabLocation::Trash), cx)
        })
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            cx.stop_propagation();
            menu(
                SidebarEvent::ContextMenu {
                    position: event.position,
                    target: SidebarTarget::Trash,
                },
                cx,
            );
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(tint))
        .on_drag_move::<ExternalPaths>(move |event: &DragMoveEvent<ExternalPaths>, window, _| {
            let inside = event.bounds.contains(&event.event.position);
            if inside {
                if let Some(view) = crate::ops::ns_view(window) {
                    // SAFETY: the window's own content view, on the main
                    // thread.
                    unsafe { crate::platform::drag::install_drop_badge_hook(view) };
                }
                set_drop_badge(DropBadge::Move);
            } else if over.get() {
                set_drop_badge(DropBadge::Copy);
            }
            over.set(inside);
        })
        .on_drop::<ExternalPaths>(|paths, window, cx| {
            let paths = paths.paths().to_vec();
            window.dispatch_action(Box::new(TrashFiles { paths }), cx);
        })
        .into_any_element()
    }
}

impl Render for Favorites {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let emit = emitter(cx);
        let hidden = crate::prefs::prefs(cx).sidebar.hidden_favorites.clone();
        let shown: Vec<(&'static str, PathBuf)> = visible_favorites(&self.existing, &hidden)
            .into_iter()
            .cloned()
            .collect();
        let mut children = Vec::new();
        if !hidden.iter().any(|h| h == DISK_USAGE_ID) {
            children.push(self.disk_usage_row(&emit, cx));
        }
        if !hidden.iter().any(|h| h == RECENTS_ID) {
            children.push(self.recents_row(&emit, cx));
        }
        if !hidden.iter().any(|h| h == TRASH_ID) {
            children.push(self.trash_row(&emit, cx));
        }
        for (id, path) in shown {
            let item = SidebarItem {
                id: SharedString::from(format!("fav-{id}")).into(),
                label: label(Self::place(id), &path).into(),
                path: Some(path.clone()),
                glyph: None,
                location: TabLocation::Local(path.clone()),
            };
            let spec = RowSpec::folder("favorites", item, path.clone())
                .with_menu(SidebarTarget::Favorite { id, path });
            children.extend(rows(spec, &self.context, &emit, cx, |row| row));
        }
        div().flex().flex_col().gap_px().children(children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn existing() -> Vec<(&'static str, PathBuf)> {
        DEFAULT_FAVORITES
            .iter()
            .filter_map(|(id, place)| {
                Some((*id, place.path_in(std::path::Path::new("/Users/me"))?))
            })
            .collect()
    }

    fn ids(list: Vec<&(&'static str, PathBuf)>) -> Vec<&'static str> {
        list.into_iter().map(|(id, _)| *id).collect()
    }

    #[test]
    fn all_show_in_order_when_nothing_is_hidden() {
        let all = existing();
        assert_eq!(
            ids(visible_favorites(&all, &[])),
            vec![
                "home",
                "applications",
                "desktop",
                "documents",
                "downloads",
                "pictures",
                "music",
                "movies"
            ]
        );
    }

    #[test]
    fn hidden_ones_are_left_out_and_come_back_in_place() {
        let all = existing();
        let mut prefs = crate::prefs::SidebarPrefs::default();
        prefs.set_favorite_hidden("music", true);
        prefs.set_favorite_hidden("movies", true);
        prefs.set_favorite_hidden("music", true);
        assert_eq!(prefs.hidden_favorites.len(), 2);
        let shown = ids(visible_favorites(&all, &prefs.hidden_favorites));
        assert!(!shown.contains(&"music") && !shown.contains(&"movies"));
        assert_eq!(shown.last(), Some(&"pictures"));
        prefs.set_favorite_hidden("music", false);
        let shown = ids(visible_favorites(&all, &prefs.hidden_favorites));
        assert_eq!(shown.last(), Some(&"music"));
    }
}
