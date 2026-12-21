//! Settings search (docs/specs/34-settings.md §3, "Search"): the field at the top
//! of the rail finds settings by title, section or related words and lists
//! them in place of the page; clicking a result opens its page at its
//! section.
//!
//! The index below names every row of the General and Customization pages
//! (and the Keybinds page). A test checks that each title still appears in
//! the settings code, so a renamed row fails it instead of drifting.

use gpui::{div, prelude::*, px, AnyElement, Context};

use super::widgets::{card, page_header};
use super::{Page, SettingsView};
use crate::theme::ActiveTheme;

/// One searchable setting: its page, the name of its section on that page
/// (as in `Page::sections`; "" on a page without sections), its title,
/// extra words it is found by, and whether this platform shows it.
pub struct Entry {
    pub page: Page,
    pub section: &'static str,
    pub title: &'static str,
    pub keywords: &'static str,
    pub offered: fn() -> bool,
}

impl Entry {
    /// Offer the entry only where `offered` says the setting is shown.
    const fn only_if(mut self, offered: fn() -> bool) -> Entry {
        self.offered = offered;
        self
    }

    /// The section's position on its page, if the page shows it here.
    pub fn section_index(&self) -> Option<usize> {
        self.page.sections().iter().position(|s| *s == self.section)
    }

    /// Whether the setting is shown on this platform.
    fn is_shown(&self) -> bool {
        let section_shown = self.page.sections().is_empty() || self.section_index().is_some();
        section_shown && (self.offered)()
    }
}

const fn general(section: &'static str, title: &'static str, keywords: &'static str) -> Entry {
    Entry {
        page: Page::General,
        section,
        title,
        keywords,
        offered: || true,
    }
}

const fn custom(section: &'static str, title: &'static str, keywords: &'static str) -> Entry {
    Entry {
        page: Page::Customization,
        section,
        title,
        keywords,
        offered: || true,
    }
}

pub const ENTRIES: &[Entry] = &[
    // General › Explorer
    general("Explorer", "Open Settings in a tab", "window preferences"),
    general(
        "Explorer",
        "Show \"..\" (up one level)",
        "parent row dot dot list view",
    ),
    general(
        "Explorer",
        "Text size",
        "font bigger larger smaller names list column sidebar tabs",
    ),
    general(
        "Explorer",
        "Double-click to open folders",
        "single click finder",
    ),
    general("Explorer", "Return opens items", "enter rename f2 keyboard"),
    general(
        "Explorer",
        "Open folders in NotFinder",
        "default app folder handler finder open .",
    )
    .only_if(|| crate::platform::CAPABILITIES.default_folder_handler),
    general("Explorer", "Filter button", "pill search slash"),
    general(
        "Explorer",
        "Ask before moving to Trash",
        "confirm confirmation delete dialog",
    ),
    general("Explorer", "Terminal mode", "command bar shell"),
    general("Explorer", "Terminal history", "scrollback output commands"),
    // General › Inspector
    general("Inspector", "Preview", "space quick look inspector panel"),
    general("Inspector", "Preview page controls", "pdf pages zoom"),
    general(
        "Inspector",
        "Information",
        "details kind size dates dimensions signature",
    ),
    // General › Command Palette
    general(
        "Command Palette",
        "Search window opacity",
        "palette transparency",
    ),
    general(
        "Command Palette",
        "Command palette history",
        "recent searches",
    ),
    // General › Sidebar
    general(
        "Sidebar",
        "Explorer folder tree",
        "windows navigation tree this mac",
    ),
    general("Sidebar", "Sidebar groups", "custom groups collections"),
    general("Sidebar", "Waterfall folder tree", "subfolders tree"),
    general("Sidebar", "Recent folders", "recents history"),
    general(
        "Sidebar",
        "Show Recents in Favorites",
        "recent files opened spotlight",
    ),
    general(
        "Sidebar",
        "Show Trash in Favorites",
        "deleted files bin empty recycle",
    ),
    // One switch per default Favorite. Their titles are built at run time
    // ("Show <Name> in Favorites"), so they are listed by the folder's
    // standard name; a test checks them against `DEFAULT_FAVORITES`.
    general("Sidebar", "Show Home in Favorites", "home folder user"),
    general("Sidebar", "Show Applications in Favorites", "apps").only_if(|| {
        nf_core::places::StandardPlace::Applications
            .path()
            .is_some()
    }),
    general("Sidebar", "Show Desktop in Favorites", ""),
    general("Sidebar", "Show Documents in Favorites", ""),
    general("Sidebar", "Show Downloads in Favorites", ""),
    general("Sidebar", "Show Pictures in Favorites", "photos images"),
    general("Sidebar", "Show Music in Favorites", "songs audio"),
    general("Sidebar", "Show Movies in Favorites", "videos films"),
    // General › Connections
    general(
        "Connections",
        "Use my ~/.ssh configuration",
        "sftp ssh keys agent server remote",
    ),
    // General › Script Actions
    general(
        "Script Actions",
        "Run script actions",
        "scripts shell right-click menu",
    ),
    general("Script Actions", "Scripts folder", "scripts location"),
    // General › Software Update
    general(
        "Software Update",
        "Software Update",
        "updates version check install relaunch github",
    ),
    // General › Developer
    general("Developer", "Frame rate meter", "fps performance"),
    // Customization › Theme
    custom("Theme", "Theme", "presets palette dark light"),
    custom(
        "Theme",
        super::customization::themes::MATCH_APPEARANCE,
        "dark mode light mode system follow",
    ),
    // Customization › Colors
    custom("Colors", "Background", "color colour window file list"),
    custom("Colors", "Text", "color colour letters"),
    custom("Colors", "Mouseover", "color colour hover highlight"),
    // Customization › Menu
    custom("Menu", "Menu color", "colour background pop-up menu"),
    custom("Menu", "Letter color", "colour menu text"),
    custom("Menu", "Opacity", "menu transparency"),
    custom("Menu", "Text size", "menu font size"),
    // Customization › App Icon, Icon Pack
    custom("App Icon", "App Icon", "dock icon"),
    custom("Icon Pack", "Icon Pack", "file icons images folder"),
    // Keybinds (no sections)
    Entry {
        page: Page::Keybinds,
        section: "",
        title: "Keybinds",
        keywords: "shortcuts keys keyboard rebind preset macos windows explorer",
        offered: || true,
    },
];

/// The entries matching `query`: every word of it must occur (ignoring
/// case) in the title, the section or page name, or the keywords. Matches
/// in the title come first; otherwise the index order (rail order) holds.
pub fn search(query: &str) -> Vec<&'static Entry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(bool, &Entry)> = ENTRIES
        .iter()
        .filter(|e| e.is_shown())
        .filter(|e| {
            let haystack = format!(
                "{} {} {} {}",
                e.title,
                section_name(e),
                e.page.title(),
                e.keywords
            )
            .to_lowercase();
            words.iter().all(|w| haystack.contains(w.as_str()))
        })
        .map(|e| {
            let title = e.title.to_lowercase();
            (words.iter().all(|w| title.contains(w.as_str())), e)
        })
        .collect();
    hits.sort_by_key(|(in_title, _)| !in_title);
    hits.into_iter().map(|(_, e)| e).collect()
}

fn section_name(entry: &Entry) -> &'static str {
    entry.section
}

/// Where a result lives: "General › Explorer", or just "Keybinds".
fn location(entry: &Entry) -> String {
    match section_name(entry) {
        "" => entry.page.title().to_string(),
        section => format!("{} › {}", entry.page.title(), section),
    }
}

/// The content blocks while a query is typed: a header and one card with
/// the results (or a note that nothing matched).
pub fn render(view: &SettingsView, cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    let theme = cx.theme().clone();
    let hits = search(&view.query);
    let rows: Vec<AnyElement> = if hits.is_empty() {
        vec![div()
            .px(px(16.))
            .py(px(12.))
            .text_color(theme.text_muted)
            .child("No settings match.")
            .into_any_element()]
    } else {
        hits.into_iter()
            .enumerate()
            .map(|(i, entry)| {
                let hover = theme.hover;
                div()
                    .id(("settings-search-result", i))
                    .px(px(16.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(div().text_color(theme.text).child(entry.title))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child(location(entry)),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_result(entry, window, cx)),
                    )
                    .into_any_element()
            })
            .collect()
    };
    vec![
        page_header("Search", "Click a setting to go to it.", &theme).into_any_element(),
        card("Results", None, rows, &theme).into_any_element(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(query: &str) -> Vec<&'static str> {
        search(query).into_iter().map(|e| e.title).collect()
    }

    #[test]
    fn finds_a_setting_by_its_title() {
        assert_eq!(titles("double-click"), ["Double-click to open folders"]);
    }

    #[test]
    fn ignores_case_and_needs_every_word() {
        assert_eq!(titles("TERMINAL hist"), ["Terminal history"]);
    }

    #[test]
    fn finds_by_related_words() {
        assert_eq!(
            titles("dark mode"),
            [super::super::customization::themes::MATCH_APPEARANCE]
        );
        assert!(titles("fps").contains(&"Frame rate meter"));
        assert_eq!(titles("confirm delete"), ["Ask before moving to Trash"]);
    }

    #[test]
    fn finds_every_setting_of_a_section_by_its_name() {
        let inspector = titles("inspector");
        for title in ["Preview", "Preview page controls", "Information"] {
            assert!(inspector.contains(&title), "{title} missing");
        }
    }

    #[test]
    fn title_matches_come_first() {
        // "Menu color" has "menu" in its title; "Opacity" only in its
        // keywords.
        let hits = titles("menu");
        assert_eq!(hits[0], "Menu color");
        assert!(hits.contains(&"Opacity"));
    }

    #[test]
    fn settings_the_platform_lacks_are_not_offered() {
        assert!(general("Explorer", "Shown", "").is_shown());
        assert!(!general("Explorer", "Lacking", "")
            .only_if(|| false)
            .is_shown());
        assert!(!custom("No such section", "Elsewhere", "").is_shown());
    }

    #[test]
    fn empty_query_finds_nothing() {
        assert!(search("").is_empty());
        assert!(search("   ").is_empty());
    }

    #[test]
    fn unknown_words_find_nothing() {
        assert!(search("zzz-not-a-setting").is_empty());
    }

    #[test]
    fn location_names_page_and_section() {
        let entry = search("frame rate")[0];
        assert_eq!(location(entry), "General › Developer");
        let keybinds = search("shortcuts")[0];
        assert_eq!(location(keybinds), "Keybinds");
    }

    #[test]
    fn every_entry_points_at_an_existing_section() {
        for e in ENTRIES {
            let sections = e.page.sections();
            assert!(
                sections.is_empty() && e.section.is_empty() || sections.contains(&e.section),
                "{} points at section {:?}",
                e.title,
                e.section
            );
        }
    }

    /// The titles of the "Show <Name> in Favorites" switches, one per
    /// default Favorite, by the folder's standard name.
    fn favorite_titles() -> Vec<String> {
        crate::sidebar::DEFAULT_FAVORITES
            .iter()
            .map(|(_, place)| format!("Show {} in Favorites", place.label()))
            .collect()
    }

    #[test]
    fn finds_the_favorites_switches() {
        assert!(titles("desktop").contains(&"Show Desktop in Favorites"));
        assert_eq!(titles("recents")[0], "Show Recents in Favorites");
        assert!(titles("trash").contains(&"Show Trash in Favorites"));
        // Recents, the Trash and one per default Favorite.
        let favorites = titles("favorites");
        assert_eq!(favorites.len(), 2 + crate::sidebar::DEFAULT_FAVORITES.len());
    }

    #[test]
    fn every_default_favorite_has_an_entry() {
        assert!(
            include_str!("general.rs").contains("\"Show {label} in Favorites\""),
            "the Favorites switches are no longer titled \"Show <Name> in Favorites\""
        );
        for title in favorite_titles() {
            assert!(
                ENTRIES.iter().any(|e| e.title == title),
                "{title} is not in the index"
            );
        }
    }

    #[test]
    fn every_title_still_exists_in_the_settings_code() {
        let code = [
            include_str!("general.rs"),
            include_str!("keybinds.rs"),
            include_str!("customization/mod.rs"),
            include_str!("customization/themes.rs"),
            include_str!("customization/colors.rs"),
            include_str!("customization/menu.rs"),
            include_str!("customization/icons.rs"),
            include_str!("../remote/settings.rs"),
        ]
        .concat();
        let favorites = favorite_titles();
        for e in ENTRIES
            .iter()
            .filter(|e| !favorites.contains(&e.title.to_string()))
        {
            let literal = format!("{:?}", e.title);
            assert!(
                code.contains(&literal),
                "{literal} is not in the settings code"
            );
        }
    }
}
