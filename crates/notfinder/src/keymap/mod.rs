//! Keybindings: the registry of rebindable actions, presets, user overrides,
//! conflict detection and GPUI key binding registration
//! (docs/specs/35-keybindings.md).
//!
//! * New rebindable action: declare it in `actions/<area>.rs` and add a
//!   [`KeyAction`] line to that file's `key_actions()`.
//! * New fixed key: one line in [`fixed::fixed_bindings`].
//! * Changing bindings at runtime: [`set_preset`], [`set_override`],
//!   [`reset_overrides`]; all persist and re-register immediately.

pub mod conflicts;
pub mod fixed;
pub mod keystroke;
pub mod registry;
pub mod store;

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{App, DummyKeyboardMapper, Global, KeyBinding, KeyBindingContextPredicate};

use keystroke::Secondary;
pub use registry::{Category, KeyAction, Preset};
use store::KeymapFile;

pub struct KeymapGlobal {
    pub file: KeymapFile,
    pub registry: Vec<KeyAction>,
    return_opens_items: bool,
}

impl Global for KeymapGlobal {}

/// The keystrokes currently bound to `action` (canonical form).
pub fn effective(action: &KeyAction, file: &KeymapFile) -> Vec<String> {
    effective_on(action, file, Secondary::HERE)
}

fn effective_on(action: &KeyAction, file: &KeymapFile, secondary: Secondary) -> Vec<String> {
    match file.overrides.get(action.id) {
        Some(Some(key)) => keystroke::normalize_on(key, secondary)
            .into_iter()
            .collect(),
        Some(None) => Vec::new(),
        None => defaults_on(action, file.preset, secondary),
    }
}

fn defaults_on(action: &KeyAction, preset: Preset, secondary: Secondary) -> Vec<String> {
    action
        .defaults(preset)
        .iter()
        .filter_map(|k| keystroke::normalize_on(k, secondary))
        .collect()
}

/// Conflicts for the current bindings (spec 35 §7).
#[allow(dead_code)] // shown by Settings › Keybinds
pub fn current_conflicts(cx: &App) -> BTreeMap<String, Vec<conflicts::ConflictWith>> {
    let global = cx.global::<KeymapGlobal>();
    find_conflicts(&global.registry, &global.file, Secondary::HERE)
}

fn find_conflicts(
    registry: &[KeyAction],
    file: &KeymapFile,
    secondary: Secondary,
) -> BTreeMap<String, Vec<conflicts::ConflictWith>> {
    let bound: Vec<_> = registry
        .iter()
        .map(|a| conflicts::Bound {
            id: a.id,
            label: a.label,
            context: a.context,
            keystrokes: effective_on(a, file, secondary),
            from_preset: defaults_on(a, file.preset, secondary),
        })
        .collect();
    conflicts::find_conflicts(&bound, conflicts::FIXED_BROWSER_KEYS)
}

pub fn init(cx: &mut App) {
    let file = KeymapFile::load();
    let registry = crate::actions::registry();
    let return_opens_items = crate::prefs::prefs(cx).explorer.return_opens_items;
    cx.set_global(KeymapGlobal {
        file,
        registry,
        return_opens_items,
    });
    apply(cx);

    // "Return opens items" changes what the fixed ↩ key does.
    cx.observe_global::<crate::prefs::PrefsGlobal>(|cx| {
        let now = crate::prefs::prefs(cx).explorer.return_opens_items;
        if now != cx.global::<KeymapGlobal>().return_opens_items {
            cx.global_mut::<KeymapGlobal>().return_opens_items = now;
            apply(cx);
        }
    })
    .detach();
}

/// Whether ↩ opens the selection (instead of renaming it): the "Return
/// opens items" preference, which the Windows Explorer preset always turns
/// on (docs/specs/00-decisions.md #13).
pub fn return_opens_items(cx: &App) -> bool {
    crate::prefs::prefs(cx).explorer.return_opens_items
        || cx
            .try_global::<KeymapGlobal>()
            .is_some_and(|g| g.file.preset == Preset::WindowsExplorer)
}

/// Re-register every key binding and refresh the menu bar's shortcuts.
pub fn apply(cx: &mut App) {
    let return_opens = return_opens_items(cx);
    let mut bindings = Vec::new();

    for fixed in fixed::fixed_bindings(return_opens) {
        let predicate = fixed.context.and_then(parse_predicate);
        match KeyBinding::load(
            fixed.keystroke,
            fixed.action,
            predicate,
            false,
            None,
            &DummyKeyboardMapper,
        ) {
            Ok(binding) => bindings.push(binding),
            Err(e) => log::error!("bad fixed key {:?}: {e}", fixed.keystroke),
        }
    }

    // Later bindings win in GPUI. Register in reverse canonical order so the
    // first action in canonical order wins a shared keystroke (spec 35 §6).
    let global = cx.global::<KeymapGlobal>();
    for action in global.registry.iter().rev() {
        let predicates = std::iter::once(action.context.predicate()).chain(action.also_in);
        for predicate in predicates.map(parse_predicate) {
            for key in effective(action, &global.file).iter().rev() {
                match KeyBinding::load(
                    key,
                    (action.build)(),
                    predicate.clone(),
                    false,
                    None,
                    &DummyKeyboardMapper,
                ) {
                    Ok(binding) => bindings.push(binding),
                    Err(e) => log::warn!("ignoring binding {key:?} for {}: {e}", action.id),
                }
            }
        }
    }

    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    crate::app::menus::install(cx);
}

fn parse_predicate(source: &str) -> Option<Rc<KeyBindingContextPredicate>> {
    match KeyBindingContextPredicate::parse(source) {
        Ok(p) => Some(Rc::new(p)),
        Err(e) => {
            log::error!("bad key context {source:?}: {e}");
            None
        }
    }
}

fn update_file(cx: &mut App, change: impl FnOnce(&mut KeymapFile)) {
    change(&mut cx.global_mut::<KeymapGlobal>().file);
    cx.global::<KeymapGlobal>().file.save(cx);
    apply(cx);
}

/// Switch preset; the user's overrides are kept.
#[allow(dead_code)] // Settings › Keybinds
pub fn set_preset(preset: Preset, cx: &mut App) {
    update_file(cx, |f| f.preset = preset);
}

/// Bind `id` to `keystroke`, or unbind it with `None`.
#[allow(dead_code)] // Settings › Keybinds
pub fn set_override(id: &str, keystroke: Option<String>, cx: &mut App) {
    update_file(cx, |f| {
        f.overrides.insert(
            id.to_string(),
            keystroke.and_then(|k| keystroke::normalize(&k)),
        );
    });
}

/// Remove all overrides: every action returns to the preset's default.
#[allow(dead_code)] // Settings › Keybinds
pub fn reset_overrides(cx: &mut App) {
    update_file(cx, |f| f.overrides.clear());
}

/// The primary binding of an action for display, e.g. "⌘T".
#[allow(dead_code)] // tooltips and the shortcut reference
pub fn display_binding(id: &str, cx: &App) -> Option<String> {
    let global = cx.try_global::<KeymapGlobal>()?;
    let action = global.registry.iter().find(|a| a.id == id)?;
    effective(action, &global.file)
        .first()
        .map(|k| keystroke::display(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_dotted() {
        let registry = crate::actions::registry();
        let mut seen = HashSet::new();
        for action in &registry {
            assert!(seen.insert(action.id), "duplicate id {}", action.id);
            assert!(action.id.contains('.'), "id {} should be dotted", action.id);
        }
    }

    #[test]
    fn every_default_keystroke_is_valid() {
        for action in crate::actions::registry() {
            for preset in Preset::ALL {
                for key in action.defaults(preset) {
                    assert!(
                        keystroke::normalize(key).is_some(),
                        "{} has invalid key {key:?}",
                        action.id
                    );
                    assert!(
                        gpui::Keystroke::parse(key).is_ok(),
                        "{} has unparsable key {key:?}",
                        action.id
                    );
                }
            }
        }
    }

    #[test]
    fn presets_are_conflict_free_on_every_platform() {
        let registry = crate::actions::registry();
        // Every preset on macOS; Windows Explorer's also where the
        // command key is Ctrl (the default there).
        let combinations = [
            (Preset::Macos, Secondary::Cmd),
            (Preset::WindowsExplorer, Secondary::Cmd),
            (Preset::WindowsExplorer, Secondary::Ctrl),
        ];
        for (preset, secondary) in combinations {
            let file = KeymapFile {
                preset,
                ..Default::default()
            };
            let conflicts = find_conflicts(&registry, &file, secondary);
            assert!(
                conflicts.is_empty(),
                "{preset:?} preset with {secondary:?} has conflicts: {conflicts:?}"
            );
        }
    }

    #[test]
    fn default_command_keys_are_ctrl_off_macos() {
        let registry = crate::actions::registry();
        let new_tab = registry.iter().find(|a| a.id == "tab.new").unwrap();
        let file = KeymapFile {
            preset: Preset::WindowsExplorer,
            ..Default::default()
        };
        assert_eq!(effective_on(new_tab, &file, Secondary::Cmd), ["cmd-t"]);
        assert_eq!(effective_on(new_tab, &file, Secondary::Ctrl), ["ctrl-t"]);
    }

    #[test]
    fn overrides_replace_and_unbind() {
        let registry = crate::actions::registry();
        let new_tab = registry.iter().find(|a| a.id == "tab.new").unwrap();
        let mut file = KeymapFile::default();
        assert_eq!(effective(new_tab, &file), vec!["cmd-t"]);
        file.overrides
            .insert("tab.new".into(), Some("cmd-shift-t".into()));
        assert_eq!(effective(new_tab, &file), vec!["cmd-shift-t"]);
        file.overrides.insert("tab.new".into(), None);
        assert!(effective(new_tab, &file).is_empty());
    }

    #[test]
    fn windows_preset_keys() {
        let registry = crate::actions::registry();
        let file = KeymapFile {
            preset: Preset::WindowsExplorer,
            ..Default::default()
        };
        let get = |id: &str| effective(registry.iter().find(|a| a.id == id).unwrap(), &file);
        assert_eq!(get("nav.open")[0], "enter");
        assert_eq!(get("nav.back"), vec!["backspace", "alt-left"]);
        assert_eq!(get("nav.parent"), vec!["alt-up"]);
        assert_eq!(get("nav.refresh"), vec!["f5"]);
        assert_eq!(get("pane.switch"), vec!["f6"]);
        assert_eq!(get("tab.new"), vec!["cmd-t"]);
    }
}
