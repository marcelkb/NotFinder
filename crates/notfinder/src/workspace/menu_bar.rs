//! The menu bar drawn at the left of the title strip off macOS (spec 35
//! §10), where the system draws none. It shows the menus `app::menus`
//! installs (GPUI keeps them: `cx.get_menus()`) and opens each as the
//! shared menu (`ui::menu`). Pointing at another title while a menu is open
//! switches to it; F10 or a tap on Alt opens the first menu from the
//! keyboard, ← → move between menus, Esc closes.

use std::any::TypeId;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    div, point, prelude::*, px, Action, AnyElement, App, Context, Div, EntityId, FocusHandle,
    Modifiers, ModifiersChangedEvent, OwnedMenu, OwnedMenuItem, Point, SharedString, Stateful,
    Window,
};

use super::overlays::Placement;
use super::Workspace;
use crate::actions::app;
use crate::theme::ActiveTheme;
use crate::ui::menu::{text_width, BarLink, ContextMenu, OpenedBy};
use crate::ui::menu_model::{MenuEntry, MenuItem};

/// Whether the app draws the menu bar (the system does on macOS).
pub const DRAWN: bool = !cfg!(target_os = "macos");
const FONT_SIZE: f32 = 12.;
/// Where the first title starts.
const START: f32 = 6.;
/// Room on each side of a title's text.
const TITLE_PAD: f32 = 9.;
/// Gap between a title's highlight and the strip's top and bottom edge.
const TITLE_INSET: f32 = 4.;

#[derive(Default)]
pub struct MenuBarState {
    /// The open menu: its index and the overlay entity showing it.
    open: Option<(usize, EntityId)>,
    /// Actions that could run where the focus was when the bar was entered.
    available: HashSet<TypeId>,
    /// That focus: the menus show the shortcuts that apply there.
    origin: Option<FocusHandle>,
    /// Alt went down on its own and no key or click followed yet.
    alt_tap: bool,
}

/// `menu` as rows of the shared menu; `available` says which actions can
/// run. Menus the system manages (Services) are left out. Pure.
pub fn entries(menu: &OwnedMenu, available: &dyn Fn(&dyn Action) -> bool) -> Vec<MenuEntry> {
    menu.items
        .iter()
        .filter_map(|item| match item {
            OwnedMenuItem::Separator => Some(MenuEntry::Separator),
            OwnedMenuItem::Submenu(sub) => Some(MenuEntry::submenu(
                sub.name.clone(),
                entries(sub, available),
            )),
            OwnedMenuItem::SystemMenu(_) => None,
            OwnedMenuItem::Action { name, action, .. } => {
                let mut row =
                    MenuItem::new(name.clone(), gpui::NoAction).enabled(available(action.as_ref()));
                row.action = action.boxed_clone();
                Some(MenuEntry::Item(row))
            }
        })
        .collect()
}

/// Each title's left and right edge, for titles whose text is `widths`
/// wide. Pure.
pub fn title_spans(widths: &[f32]) -> Vec<(f32, f32)> {
    let mut left = START;
    widths
        .iter()
        .map(|width| {
            let span = (left, left + width + 2. * TITLE_PAD);
            left = span.1;
            span
        })
        .collect()
}

/// Whether a modifier change ends an Alt tap: Alt was down alone, and now
/// all modifiers are up. Pure.
fn completes_alt_tap(tapping: bool, modifiers: Modifiers) -> bool {
    tapping && !modifiers.modified()
}

fn alt_alone(modifiers: Modifiers) -> bool {
    modifiers.alt && modifiers.number_of_modifiers() == 1
}

/// The menus' titles and where they sit in the strip.
struct Titles {
    names: Vec<SharedString>,
    spans: Vec<(f32, f32)>,
}

fn titles(window: &Window, cx: &App) -> Option<Titles> {
    let names: Vec<SharedString> = cx.get_menus()?.into_iter().map(|m| m.name).collect();
    let widths: Vec<f32> = names
        .iter()
        .map(|name| text_width(name, FONT_SIZE, window))
        .collect();
    let spans = title_spans(&widths);
    Some(Titles { names, spans })
}

impl Workspace {
    /// The index of the bar's menu on screen, if one is.
    fn open_bar_menu(&self) -> Option<usize> {
        let (index, id) = self.chrome.menu_bar.open?;
        (self.overlay_view_id() == Some(id)).then_some(index)
    }

    /// The titles for the title strip's left end, and the width they take.
    pub(super) fn render_menu_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, f32)> {
        if !DRAWN {
            return None;
        }
        let Titles { names, spans } = titles(window, cx)?;
        let theme = cx.theme();
        let (hover, text, muted) = (theme.hover, theme.text, theme.text_muted);
        let open = self.open_bar_menu();
        let width = spans.last().map_or(0., |span| span.1);
        let titles = names
            .into_iter()
            .zip(spans)
            .enumerate()
            .map(|(ix, (name, span))| {
                div()
                    .id(("menu-title", ix))
                    .absolute()
                    .left(px(span.0))
                    .top(px(TITLE_INSET))
                    .bottom(px(TITLE_INSET))
                    .w(px(span.1 - span.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .text_size(px(FONT_SIZE))
                    .text_color(muted)
                    .when(open == Some(ix), |d| d.bg(hover).text_color(text))
                    .hover(move |s| s.bg(hover).text_color(text))
                    // Above the strip's drag area, so a click opens the menu.
                    .occlude()
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.show_bar_menu(ix, OpenedBy::Mouse, window, cx)
                    }))
                    .child(name)
            });
        let bar = div()
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(px(width))
            .children(titles);
        Some((bar.into_any_element(), width))
    }

    /// Open menu `index` below its title, replacing an open one.
    fn show_bar_menu(
        &mut self,
        index: usize,
        opened_by: OpenedBy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = cx
            .get_menus()
            .and_then(|menus| menus.into_iter().nth(index))
        else {
            return;
        };
        let Some(Titles { spans, .. }) = titles(window, cx) else {
            return;
        };
        if self.open_bar_menu().is_none() {
            // Taken while the focus is still where the user works: once a
            // menu is open the focus is in it, where those actions are not.
            self.chrome.menu_bar.origin = window.focused(cx);
            self.chrome.menu_bar.available = window
                .available_actions(cx)
                .iter()
                .map(|action| action.as_any().type_id())
                .collect();
        }
        let available = &self.chrome.menu_bar.available;
        let rows = entries(&menu, &|action| {
            available.contains(&action.as_any().type_id())
        });
        let at = point(px(spans[index].0), crate::title_strip::HEIGHT);
        let workspace = cx.entity().downgrade();
        let bar = BarLink {
            titles: spans,
            height: f32::from(crate::title_strip::HEIGHT),
            current: index,
            open: Rc::new(move |ix, by, window, cx| {
                workspace
                    .update(cx, |ws, cx| ws.show_bar_menu(ix, by, window, cx))
                    .ok();
            }),
        };
        let origin = self.chrome.menu_bar.origin.clone();
        let view = cx.new(|cx| {
            let menu = ContextMenu::new(rows, at, cx).in_bar(bar).hints_for(origin);
            match opened_by {
                OpenedBy::Keyboard => menu.highlight_first(),
                OpenedBy::Mouse => menu,
            }
        });
        self.chrome.menu_bar.open = Some((index, view.entity_id()));
        self.show_overlay(view, Placement::At(Point::default()), window, cx);
    }

    /// F10 or an Alt tap: open the first menu, or close the open one.
    fn toggle_menu_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_bar_menu().is_some() {
            self.dismiss_overlay(window, cx);
        } else if !self.has_overlay() {
            self.show_bar_menu(0, OpenedBy::Keyboard, window, cx);
        }
    }

    fn on_menu_bar_modifiers(
        &mut self,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tapping = self.chrome.menu_bar.alt_tap;
        self.chrome.menu_bar.alt_tap = alt_alone(modifiers);
        if completes_alt_tap(tapping, modifiers) {
            self.toggle_menu_bar(window, cx);
        }
    }
}

/// F10 and the Alt tap (a key or click in between is no tap: Alt+F4,
/// Alt+drag).
pub(super) fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    if !DRAWN {
        return element;
    }
    element
        .on_action(
            cx.listener(|ws, _: &app::OpenMenuBar, window, cx| ws.toggle_menu_bar(window, cx)),
        )
        .on_modifiers_changed(
            cx.listener(|ws, event: &ModifiersChangedEvent, window, cx| {
                ws.on_menu_bar_modifiers(event.modifiers, window, cx)
            }),
        )
        .capture_key_down(cx.listener(|ws, _, _, _| ws.chrome.menu_bar.alt_tap = false))
        .capture_any_mouse_down(cx.listener(|ws, _, _, _| ws.chrome.menu_bar.alt_tap = false))
}

#[cfg(test)]
mod tests {
    use super::*;

    gpui::actions!(menu_bar_test, [Open, Close]);

    fn menu(items: Vec<OwnedMenuItem>) -> OwnedMenu {
        OwnedMenu {
            name: "File".into(),
            items,
        }
    }

    fn action(name: &str, action: impl Action) -> OwnedMenuItem {
        OwnedMenuItem::Action {
            name: name.into(),
            action: Box::new(action),
            os_action: None,
        }
    }

    fn only_open(action: &dyn Action) -> bool {
        action.as_any().type_id() == TypeId::of::<Open>()
    }

    // ===== Core behavior =====

    #[test]
    fn actions_become_items_enabled_where_they_can_run() {
        let rows = entries(
            &menu(vec![action("Open", Open), action("Close", Close)]),
            &only_open,
        );
        let states: Vec<(String, bool, &str)> = rows
            .iter()
            .map(|row| match row {
                MenuEntry::Item(item) => (item.label.to_string(), item.enabled, item.action.name()),
                _ => panic!("only items expected"),
            })
            .collect();
        assert_eq!(
            states,
            vec![
                ("Open".into(), true, "menu_bar_test::Open"),
                ("Close".into(), false, "menu_bar_test::Close"),
            ]
        );
    }

    #[test]
    fn separators_and_submenus_are_kept() {
        let rows = entries(
            &menu(vec![
                action("Open", Open),
                OwnedMenuItem::Separator,
                OwnedMenuItem::Submenu(OwnedMenu {
                    name: "Sort By".into(),
                    items: vec![action("Close", Close)],
                }),
            ]),
            &only_open,
        );
        assert!(matches!(rows[1], MenuEntry::Separator));
        match &rows[2] {
            MenuEntry::Submenu { label, entries } => {
                assert_eq!(label.as_ref(), "Sort By");
                assert!(matches!(&entries[0], MenuEntry::Item(item) if !item.enabled));
            }
            _ => panic!("submenu expected"),
        }
    }

    #[test]
    fn titles_sit_side_by_side() {
        let pad = 2. * TITLE_PAD;
        assert_eq!(
            title_spans(&[20., 30.]),
            vec![
                (START, START + 20. + pad),
                (START + 20. + pad, START + 50. + 2. * pad)
            ]
        );
    }

    #[test]
    fn alt_alone_then_released_is_a_tap() {
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        assert!(alt_alone(alt));
        assert!(completes_alt_tap(true, Modifiers::default()));
    }

    // ===== Coverage and null checks =====

    #[test]
    fn alt_with_another_modifier_is_no_tap() {
        let ctrl_alt = Modifiers {
            alt: true,
            control: true,
            ..Default::default()
        };
        assert!(!alt_alone(ctrl_alt));
        assert!(!completes_alt_tap(false, Modifiers::default()));
        assert!(!completes_alt_tap(true, Modifiers::shift()));
    }

    #[test]
    fn an_empty_bar_has_no_titles() {
        assert!(title_spans(&[]).is_empty());
        assert!(entries(&menu(vec![]), &only_open).is_empty());
    }
}
