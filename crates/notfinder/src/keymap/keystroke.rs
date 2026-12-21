//! Keystroke strings: canonical form and display (spec 35 §1).
//!
//! Canonical form is GPUI's syntax with modifiers in the fixed order
//! `cmd-ctrl-alt-shift-fn-` followed by the key as GPUI reports it. Shifted
//! punctuation arrives as the shifted character without `shift` (⇧⌘. is
//! `cmd->`), so bindings are stored that way.
//!
//! Default bindings are written with `secondary-`, the platform's command
//! key: ⌘ on macOS, Ctrl elsewhere (GPUI's meaning). Normalizing resolves
//! it, so canonical strings only ever hold `cmd` or `ctrl`.

/// What `secondary-` stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secondary {
    Cmd,
    Ctrl,
}

impl Secondary {
    /// This platform's: ⌘ on macOS, Ctrl elsewhere.
    pub const HERE: Secondary = if cfg!(target_os = "macos") {
        Secondary::Cmd
    } else {
        Secondary::Ctrl
    };
}

/// Normalize a keystroke string, or `None` if it isn't one.
pub fn normalize(source: &str) -> Option<String> {
    normalize_on(source, Secondary::HERE)
}

/// Normalize a keystroke string with `secondary-` standing for `secondary`.
pub fn normalize_on(source: &str, secondary: Secondary) -> Option<String> {
    let source = source.trim();
    if source.is_empty() || source.contains(char::is_whitespace) {
        return None;
    }
    let (mut cmd, mut ctrl, mut alt, mut shift, mut func) = (false, false, false, false, false);
    let mut rest = source;
    let mut key = loop {
        // The key itself may be "-" ("cmd--", or a bare "-").
        if rest == "-" {
            break "-".to_string();
        }
        let Some(i) = rest.find('-') else {
            break rest.to_string();
        };
        let (part, tail) = (&rest[..i], &rest[i + 1..]);
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "super" | "win" => cmd = true,
            "secondary" | "platform" => match secondary {
                Secondary::Cmd => cmd = true,
                Secondary::Ctrl => ctrl = true,
            },
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "opt" => alt = true,
            "shift" => shift = true,
            "fn" | "function" => func = true,
            _ => return None,
        }
        if tail.is_empty() {
            return None;
        }
        rest = tail;
    };
    if key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_uppercase()) {
        shift = true;
        key.make_ascii_lowercase();
    } else if key.len() > 1 {
        key.make_ascii_lowercase();
        key = match key.as_str() {
            "return" => "enter".into(),
            "esc" => "escape".into(),
            "page_up" | "pgup" => "pageup".into(),
            "page_down" | "pgdn" => "pagedown".into(),
            _ => key,
        };
    }
    let mut out = String::new();
    for (on, name) in [
        (cmd, "cmd"),
        (ctrl, "ctrl"),
        (alt, "alt"),
        (shift, "shift"),
        (func, "fn"),
    ] {
        if on {
            out.push_str(name);
            out.push('-');
        }
    }
    out.push_str(&key);
    Some(out)
}

/// The unshifted key for a shifted punctuation character on a US layout.
fn unshifted(key: &str) -> Option<&'static str> {
    Some(match key {
        ">" => ".",
        "<" => ",",
        "}" => "]",
        "{" => "[",
        "?" => "/",
        ":" => ";",
        "\"" => "'",
        "|" => "\\",
        "+" => "=",
        "_" => "-",
        "~" => "`",
        "!" => "1",
        "@" => "2",
        "#" => "3",
        "$" => "4",
        "%" => "5",
        "^" => "6",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        ")" => "0",
        _ => return None,
    })
}

fn key_symbol(key: &str) -> String {
    match key {
        "enter" => "↩".into(),
        "escape" => "⎋".into(),
        "backspace" => "⌫".into(),
        "delete" => "⌦".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "space" => "␣".into(),
        "tab" => "⇥".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        other => other.to_uppercase(),
    }
}

/// Display a keystroke the platform's way: macOS symbols on macOS,
/// Windows-style words elsewhere (see [`display_on`]).
pub fn display(keystroke: &str) -> String {
    display_on(keystroke, Secondary::HERE)
}

/// A keystroke inside a sentence ("⌫ clears it", "Also ⇧Space"): as
/// [`display`], except that macOS text spells out the keys whose symbols
/// are hard to read on their own: "Space", "Esc" and "fn⌫" (forward delete
/// on a laptop keyboard).
pub fn in_prose(keystroke: &str) -> String {
    in_prose_on(keystroke, Secondary::HERE)
}

fn in_prose_on(keystroke: &str, secondary: Secondary) -> String {
    let shown = display_on(keystroke, secondary);
    match secondary {
        Secondary::Cmd => shown
            .replace('␣', "Space")
            .replace('⎋', "Esc")
            .replace('⌦', "fn⌫"),
        Secondary::Ctrl => shown,
    }
}

/// Display a keystroke as it is shown where `secondary-` means
/// `secondary`: with Cmd, macOS symbols (⌘⇧N); with Ctrl, Windows-style
/// words (Ctrl+Shift+N).
pub fn display_on(keystroke: &str, secondary: Secondary) -> String {
    match secondary {
        Secondary::Cmd => display_mac(keystroke),
        Secondary::Ctrl => display_windows(keystroke),
    }
}

/// Display a keystroke with macOS symbols in the order ⌘ ⌃ ⌥ ⇧, e.g.
/// `cmd->` → `⌘⇧.` and `ctrl-shift-tab` → `⌃⇧⇥`.
fn display_mac(keystroke: &str) -> String {
    let Some(canonical) = normalize(keystroke) else {
        return keystroke.to_string();
    };
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = canonical.as_str();
    for prefix in ["cmd-", "ctrl-", "alt-", "shift-", "fn-"] {
        if rest.len() > prefix.len() && rest.starts_with(prefix) {
            parts.push(prefix);
            rest = &rest[prefix.len()..];
        }
    }
    let (mut shift, mut key) = (parts.contains(&"shift-"), rest.to_string());
    if let Some(base) = unshifted(rest) {
        shift = true;
        key = base.to_string();
    }
    let mut out = String::new();
    if parts.contains(&"cmd-") {
        out.push('⌘');
    }
    if parts.contains(&"ctrl-") {
        out.push('⌃');
    }
    if parts.contains(&"alt-") {
        out.push('⌥');
    }
    if shift {
        out.push('⇧');
    }
    if parts.contains(&"fn-") {
        out.push_str("fn");
    }
    out.push_str(&key_symbol(&key));
    out
}

/// Display a keystroke the way Windows menus do: modifiers as words in
/// the order Ctrl, Win, Alt, Shift, joined with "+" (`ctrl-shift-n` →
/// `Ctrl+Shift+N`, `alt-left` → `Alt+Left`).
fn display_windows(keystroke: &str) -> String {
    let Some(canonical) = normalize_on(keystroke, Secondary::Ctrl) else {
        return keystroke.to_string();
    };
    let mut rest = canonical.as_str();
    let mut held = Vec::new();
    for prefix in ["cmd-", "ctrl-", "alt-", "shift-", "fn-"] {
        if rest.len() > prefix.len() && rest.starts_with(prefix) {
            held.push(prefix);
            rest = &rest[prefix.len()..];
        }
    }
    let mut key = rest.to_string();
    let mut shift = held.contains(&"shift-");
    if let Some(base) = unshifted(rest) {
        shift = true;
        key = base.to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    for (prefix, word) in [("ctrl-", "Ctrl"), ("cmd-", "Win"), ("alt-", "Alt")] {
        if held.contains(&prefix) {
            parts.push(word.into());
        }
    }
    if shift {
        parts.push("Shift".into());
    }
    if held.contains(&"fn-") {
        parts.push("Fn".into());
    }
    parts.push(key_word(&key));
    parts.join("+")
}

fn key_word(key: &str) -> String {
    match key {
        "enter" => "Enter".into(),
        "escape" => "Esc".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Del".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "space" => "Space".into(),
        "tab" => "Tab".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        other => other.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_order() {
        assert_eq!(normalize("shift-cmd-n").as_deref(), Some("cmd-shift-n"));
        assert_eq!(normalize("alt-cmd-l").as_deref(), Some("cmd-alt-l"));
        assert_eq!(
            normalize("ctrl-shift-tab").as_deref(),
            Some("ctrl-shift-tab")
        );
        assert_eq!(normalize("cmd-N").as_deref(), Some("cmd-shift-n"));
        assert_eq!(normalize("Return").as_deref(), Some("enter"));
        assert_eq!(normalize("cmd->").as_deref(), Some("cmd->"));
    }

    #[test]
    fn secondary_is_the_platforms_command_key() {
        assert_eq!(
            normalize_on("secondary-shift-n", Secondary::Cmd).as_deref(),
            Some("cmd-shift-n")
        );
        assert_eq!(
            normalize_on("alt-secondary-l", Secondary::Ctrl).as_deref(),
            Some("ctrl-alt-l")
        );
        assert_eq!(
            normalize_on("cmd-q", Secondary::Ctrl).as_deref(),
            Some("cmd-q")
        );
    }

    #[test]
    fn minus_key() {
        assert_eq!(normalize("cmd--").as_deref(), Some("cmd--"));
        assert_eq!(normalize("-").as_deref(), Some("-"));
        assert_eq!(display_mac("cmd--"), "⌘-");
        assert_eq!(display_mac("-"), "-");
    }

    #[test]
    fn invalid() {
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("hyper-x"), None);
        assert_eq!(normalize("cmd-"), None);
        assert_eq!(normalize("cmd-k cmd-s"), None);
    }

    #[test]
    fn windows_shows_words() {
        let win = |k| display_on(k, Secondary::Ctrl);
        assert_eq!(win("secondary-shift-n"), "Ctrl+Shift+N");
        assert_eq!(win("ctrl->"), "Ctrl+Shift+.");
        assert_eq!(win("alt-left"), "Alt+Left");
        assert_eq!(win("delete"), "Del");
        assert_eq!(win("f6"), "F6");
        assert_eq!(win("cmd-e"), "Win+E");
    }

    #[test]
    fn prose_spells_out_hard_symbols_on_macos() {
        let mac = |k| in_prose_on(k, Secondary::Cmd);
        assert_eq!(mac("shift-space"), "⇧Space");
        assert_eq!(mac("escape"), "Esc");
        assert_eq!(mac("delete"), "fn⌫");
        assert_eq!(mac("secondary-p"), "⌘P");
        assert_eq!(in_prose_on("shift-space", Secondary::Ctrl), "Shift+Space");
    }

    #[test]
    fn display_symbols() {
        assert_eq!(display_mac("cmd->"), "⌘⇧.");
        assert_eq!(display_mac("cmd-}"), "⌘⇧]");
        assert_eq!(display_mac("cmd-shift-n"), "⌘⇧N");
        assert_eq!(display_mac("alt-cmd-l"), "⌘⌥L");
        assert_eq!(display_mac("cmd-up"), "⌘↑");
        assert_eq!(display_mac("ctrl-shift-tab"), "⌃⇧⇥");
        assert_eq!(display_mac("f2"), "F2");
        assert_eq!(display_mac("cmd-backspace"), "⌘⌫");
        assert_eq!(display_mac("/"), "/");
    }
}
