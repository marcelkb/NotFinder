//! Conflict detection for the Keybinds page (spec 35 §7). Pure.

use super::keystroke::in_prose;
use std::collections::BTreeMap;

use super::registry::KeyContext;

/// One action's current binding, as input for [`find_conflicts`].
#[derive(Clone, Debug)]
pub struct Bound<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub context: KeyContext,
    /// Canonical keystrokes currently bound (see `keystroke::normalize`).
    pub keystrokes: Vec<String>,
    /// Keystrokes that come from the active preset's defaults (not user
    /// overrides). A preset may deliberately take over a fixed key.
    pub from_preset: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictWith {
    /// Another action in the same context has the same keystroke.
    Action {
        id: String,
        label: String,
        keystroke: String,
    },
    /// A fixed browser key, described like "Space (preview)".
    Fixed {
        keystroke: String,
        description: String,
    },
}

/// Fixed browser keys (spec 35 §4) with what they do.
pub const FIXED_BROWSER_KEYS: &[(&str, &str)] = &[
    ("space", "preview"),
    ("shift-space", "Quick Look"),
    ("enter", "rename / open"),
    ("backspace", "enclosing folder"),
    ("delete", "Move to Trash"),
    ("escape", "clear selection"),
    ("up", "move selection"),
    ("down", "move selection"),
    ("left", "move selection"),
    ("right", "move selection"),
    ("home", "first item"),
    ("end", "last item"),
    ("pageup", "page up"),
    ("pagedown", "page down"),
];

/// For every action involved in a conflict, what it conflicts with.
/// Actions without conflicts are absent from the map.
pub fn find_conflicts(
    actions: &[Bound<'_>],
    fixed: &[(&str, &'static str)],
) -> BTreeMap<String, Vec<ConflictWith>> {
    let mut out: BTreeMap<String, Vec<ConflictWith>> = BTreeMap::new();
    for (i, a) in actions.iter().enumerate() {
        for key in &a.keystrokes {
            for (j, b) in actions.iter().enumerate() {
                if i != j && a.context == b.context && b.keystrokes.contains(key) {
                    out.entry(a.id.to_string())
                        .or_default()
                        .push(ConflictWith::Action {
                            id: b.id.to_string(),
                            label: b.label.to_string(),
                            keystroke: key.clone(),
                        });
                }
            }
            if a.context == KeyContext::Browser && !a.from_preset.contains(key) {
                if let Some((_, purpose)) = fixed.iter().find(|(k, _)| k == key) {
                    out.entry(a.id.to_string())
                        .or_default()
                        .push(ConflictWith::Fixed {
                            keystroke: key.clone(),
                            description: format!("{} ({purpose})", in_prose(key)),
                        });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound<'a>(id: &'a str, context: KeyContext, keys: &[&str], preset: &[&str]) -> Bound<'a> {
        Bound {
            id,
            label: id,
            context,
            keystrokes: keys.iter().map(|k| k.to_string()).collect(),
            from_preset: preset.iter().map(|k| k.to_string()).collect(),
        }
    }

    #[test]
    fn same_key_same_context_conflicts() {
        let actions = [
            bound("a", KeyContext::Browser, &["cmd-c"], &["cmd-c"]),
            bound("b", KeyContext::Browser, &["cmd-c"], &[]),
            bound("c", KeyContext::Browser, &["cmd-d"], &["cmd-d"]),
        ];
        let conflicts = find_conflicts(&actions, FIXED_BROWSER_KEYS);
        assert_eq!(conflicts.len(), 2);
        assert!(matches!(&conflicts["a"][0], ConflictWith::Action { id, .. } if id == "b"));
        assert!(!conflicts.contains_key("c"));
    }

    #[test]
    fn different_contexts_do_not_conflict() {
        let actions = [
            bound("sel.all", KeyContext::Browser, &["cmd-a"], &["cmd-a"]),
            bound(
                "palette.select_all",
                KeyContext::PaletteEditing,
                &["cmd-a"],
                &["cmd-a"],
            ),
        ];
        assert!(find_conflicts(&actions, FIXED_BROWSER_KEYS).is_empty());
    }

    #[test]
    fn user_binding_on_fixed_key_conflicts() {
        let actions = [bound("file.info", KeyContext::Browser, &["space"], &[])];
        let conflicts = find_conflicts(&actions, FIXED_BROWSER_KEYS);
        assert_eq!(
            conflicts["file.info"],
            vec![ConflictWith::Fixed {
                keystroke: "space".into(),
                description: format!("{} (preview)", in_prose("space"))
            }]
        );
    }

    #[test]
    fn preset_may_take_over_fixed_keys() {
        let actions = [bound(
            "nav.open",
            KeyContext::Browser,
            &["enter"],
            &["enter"],
        )];
        assert!(find_conflicts(&actions, FIXED_BROWSER_KEYS).is_empty());
    }
}
