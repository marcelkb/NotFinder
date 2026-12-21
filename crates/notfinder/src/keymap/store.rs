//! `keymap.json`: the chosen preset and the user's overrides (spec 35 §8).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::registry::Preset;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeymapFile {
    pub preset: Preset,
    /// Action id → keystroke, or `null` for explicitly unbound. Unknown ids
    /// are ignored when applying.
    pub overrides: BTreeMap<String, Option<String>>,
}

impl KeymapFile {
    pub fn load() -> Self {
        crate::paths::read_json(&crate::paths::keymap_file()).unwrap_or_default()
    }

    /// Save in the background.
    pub fn save(&self, cx: &gpui::App) {
        let file = self.clone();
        cx.background_executor()
            .spawn(async move {
                let path = crate::paths::keymap_file();
                let result = serde_json::to_vec_pretty(&file)
                    .map_err(std::io::Error::other)
                    .and_then(|json| crate::paths::write_atomic(&path, &json));
                if let Err(e) = result {
                    log::error!("can't save {}: {e}", path.display());
                }
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format() {
        let json = r#"{ "preset": "windows_explorer", "overrides": { "tab.new": "cmd-t", "nav.refresh": null } }"#;
        let file: KeymapFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.preset, Preset::WindowsExplorer);
        assert_eq!(file.overrides["tab.new"].as_deref(), Some("cmd-t"));
        assert_eq!(file.overrides["nav.refresh"], None);
        let empty: KeymapFile = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.preset, Preset::default());
    }
}
