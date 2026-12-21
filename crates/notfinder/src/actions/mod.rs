//! Every user command as a GPUI action, grouped by area: one file per area.
//!
//! Each area file declares its actions (`actions!` or `#[derive(Action)]`)
//! and lists the rebindable ones in `key_actions()`. To add an action to an
//! area, edit only that area's file. To add an area, create the file, declare
//! it below and add one line to [`registry`].
//!
//! Handlers live with the code they act on: workspace-wide commands are
//! registered in `workspace/actions.rs`, list keys in `listing/keyboard.rs`,
//! app commands in `app/mod.rs`.

pub mod app;
pub mod chrome;
pub mod cloud;
pub mod disk_usage;
pub mod duplicates;
pub mod file_ops;
pub mod help;
pub mod image_tools;
pub mod listing;
pub mod navigation;
pub mod preview;
pub mod remote;
pub mod scripts;
pub mod search;
pub mod selection;
pub mod sidebar;
pub mod tabs;
pub mod view;

use crate::keymap::KeyAction;

/// Every rebindable action in canonical order (spec 35 §2). Earlier entries
/// win when two actions share a keystroke.
pub fn registry() -> Vec<KeyAction> {
    let mut all = Vec::new();
    // Palette & search: the palette module adds its actions here.
    all.extend(search::key_actions());
    all.extend(tabs::key_actions());
    all.extend(navigation::key_actions());
    all.extend(selection::key_actions());
    all.extend(file_ops::key_actions());
    all.extend(view::key_actions());
    all.extend(help::key_actions());
    all.extend(chrome::key_actions());
    all.extend(preview::key_actions());
    all.extend(scripts::key_actions());
    offered(all)
}

/// The actions this platform offers.
fn offered(mut actions: Vec<KeyAction>) -> Vec<KeyAction> {
    actions.retain(|action| (action.offered)());
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::registry::Category;

    #[test]
    fn actions_the_platform_lacks_are_left_out() {
        gpui::actions!(test, [Kept, Dropped]);
        let actions = offered(vec![
            KeyAction::new::<Kept>("test.kept", "Kept", Category::Help),
            KeyAction::new::<Dropped>("test.dropped", "Dropped", Category::Help).only_if(|| false),
        ]);
        let ids: Vec<_> = actions.iter().map(|a| a.id).collect();
        assert_eq!(ids, ["test.kept"]);
    }
}
