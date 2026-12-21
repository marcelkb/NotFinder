//! The rebindable-action model (docs/specs/35-keybindings.md §1–3,
//! 00-decisions.md #13).
//!
//! Each area declares its actions in `actions/<area>.rs` and lists them as
//! [`KeyAction`]s in that file's `key_actions()`. `actions::registry()`
//! concatenates the areas in canonical order.

use gpui::Action;
use serde::{Deserialize, Serialize};

pub type BuildAction = fn() -> Box<dyn Action>;

/// Keymap presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[serde(alias = "mac_os")]
    Macos,
    WindowsExplorer,
}

/// The platform's own habits: macOS on macOS, Windows Explorer elsewhere.
/// The macOS preset relies on ⌃ and ⌘ being two keys (⌃1 selects a tab,
/// ⌘1 picks a view), which they aren't where the command key is Ctrl.
impl Default for Preset {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Preset::Macos
        } else {
            Preset::WindowsExplorer
        }
    }
}

#[allow(dead_code)] // Settings › Keybinds lists the presets
impl Preset {
    pub const ALL: [Preset; 2] = [Preset::Macos, Preset::WindowsExplorer];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Macos => "macOS",
            Preset::WindowsExplorer => "Windows Explorer",
        }
    }
}

/// Where an action's binding applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyContext {
    /// Ordinary actions, dispatched from the main window whenever no text
    /// field has the keyboard.
    Browser,
    /// Text editing inside the command palette.
    PaletteEditing,
}

impl KeyContext {
    /// The GPUI key-context predicate the binding is registered with.
    pub fn predicate(self) -> &'static str {
        match self {
            KeyContext::Browser => "!TextInput",
            KeyContext::PaletteEditing => "Palette",
        }
    }
}

/// Groups on the Keybinds page, in display order. Palette, Preview and
/// Help actions are added by their areas.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    PaletteAndSearch,
    TabsAndPanes,
    Navigation,
    SelectionAndClipboard,
    FileOperations,
    View,
    Preview,
    Help,
    PaletteEditing,
}

#[allow(dead_code)] // Settings › Keybinds shows the group titles
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::PaletteAndSearch => "Palette & search",
            Category::TabsAndPanes => "Tabs & panes",
            Category::Navigation => "Navigation",
            Category::SelectionAndClipboard => "Selection & clipboard",
            Category::FileOperations => "File operations",
            Category::View => "View",
            Category::Preview => "Preview",
            Category::Help => "Help",
            Category::PaletteEditing => "Palette text editing",
        }
    }
}

/// One rebindable command.
#[derive(Clone)]
pub struct KeyAction {
    /// Stable id used in `keymap.json`, e.g. `nav.back`.
    pub id: &'static str,
    pub label: &'static str,
    #[allow(dead_code)] // Settings › Keybinds groups rows by category
    pub category: Category,
    pub context: KeyContext,
    /// A fixed key that also runs the action (see `keymap::fixed`), shown
    /// under the label as "Also ⌫" where this platform binds it.
    pub also: Option<&'static str>,
    /// Creates the GPUI action.
    pub build: BuildAction,
    /// macOS preset defaults; the first one is the primary binding.
    pub mac: &'static [&'static str],
    /// Windows Explorer preset defaults; `None` keeps the macOS defaults.
    pub windows: Option<&'static [&'static str]>,
    /// A key context where the action's keys also work although a text
    /// field has the keyboard (⌘P / ⌘F in the terminal bar).
    pub also_in: Option<&'static str>,
    /// Whether this platform offers the action at all; the registry
    /// leaves it out otherwise (no key, no palette entry).
    pub offered: fn() -> bool,
}

fn build_default<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

impl KeyAction {
    /// An action that can be built with `Default`.
    pub fn new<A: Action + Default>(
        id: &'static str,
        label: &'static str,
        category: Category,
    ) -> Self {
        Self::with_builder(id, label, category, build_default::<A>)
    }

    /// An action that carries data, built by `build`.
    pub fn with_builder(
        id: &'static str,
        label: &'static str,
        category: Category,
        build: BuildAction,
    ) -> Self {
        KeyAction {
            id,
            label,
            category,
            context: if category == Category::PaletteEditing {
                KeyContext::PaletteEditing
            } else {
                KeyContext::Browser
            },
            also: None,
            build,
            mac: &[],
            windows: None,
            also_in: None,
            offered: || true,
        }
    }

    /// Offer the action only where `offered` says the platform can do it.
    pub fn only_if(mut self, offered: fn() -> bool) -> Self {
        self.offered = offered;
        self
    }

    /// macOS defaults (also used by Windows Explorer unless overridden).
    pub fn mac(mut self, keys: &'static [&'static str]) -> Self {
        self.mac = keys;
        self
    }

    /// Windows Explorer defaults; `&[]` leaves the action unbound there.
    pub fn windows(mut self, keys: &'static [&'static str]) -> Self {
        self.windows = Some(keys);
        self
    }

    /// Also bind the action's keys in key context `context`.
    pub fn also_in(mut self, context: &'static str) -> Self {
        self.also_in = Some(context);
        self
    }

    pub fn also(mut self, keystroke: &'static str) -> Self {
        self.also = Some(keystroke);
        self
    }

    /// "Also ⌫" under the label, if the `also` key is a fixed key here.
    pub fn also_hint(&self) -> Option<String> {
        self.also
            .filter(|k| super::fixed::is_fixed(k))
            .map(|k| format!("Also {}", super::keystroke::in_prose(k)))
    }

    /// The preset's default keystrokes.
    pub fn defaults(&self, preset: Preset) -> &'static [&'static str] {
        match preset {
            Preset::Macos => self.mac,
            Preset::WindowsExplorer => self.windows.unwrap_or(self.mac),
        }
    }
}
