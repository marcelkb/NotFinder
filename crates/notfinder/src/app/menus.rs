//! The menu bar (spec 35 §10). Each menu is built by its own function;
//! an area adds its items to the menu it belongs in. Shortcuts shown next
//! to items come from the current keymap and update when it changes
//! (`keymap::apply` re-installs the menus).

use gpui::{App, Menu, MenuItem, OsAction, SystemMenuType};

use nf_core::places::StandardPlace;

use crate::actions::{app, file_ops, listing, navigation as nav, selection as sel, tabs, view};
use crate::platform::CAPABILITIES;

/// `item` when the platform offers it.
fn offered(available: bool, item: MenuItem) -> Option<MenuItem> {
    available.then_some(item)
}

pub fn install(cx: &mut App) {
    cx.set_menus(vec![
        app_menu(),
        file_menu(),
        edit_menu(),
        view_menu(),
        go_menu(),
        window_menu(),
        crate::settings::shortcuts::help_menu(),
    ]);
}

fn app_menu() -> Menu {
    Menu {
        name: "NotFinder".into(),
        items: [
            offered(
                CAPABILITIES.about_panel,
                MenuItem::action("About NotFinder", app::About),
            ),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Settings…", app::OpenSettings)),
            Some(MenuItem::separator()),
            Some(MenuItem::os_submenu("Services", SystemMenuType::Services)),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Hide NotFinder", app::Hide)),
            Some(MenuItem::action("Hide Others", app::HideOthers)),
            Some(MenuItem::action("Show All", app::ShowAll)),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Quit NotFinder", app::Quit)),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn file_menu() -> Menu {
    Menu {
        name: "File".into(),
        items: [
            Some(MenuItem::action("New Tab", tabs::NewTab)),
            Some(MenuItem::action("New Folder", file_ops::NewFolder)),
            Some(MenuItem::action("New File", file_ops::NewFile)),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Open", nav::Open)),
            Some(MenuItem::action(
                "Open in New Tab",
                tabs::OpenFolderInNewTab,
            )),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Rename", file_ops::Rename)),
            Some(MenuItem::action(
                "Rename Selected Items…",
                file_ops::BatchRename,
            )),
            Some(MenuItem::action("Duplicate", file_ops::Duplicate)),
            offered(
                CAPABILITIES.aliases,
                MenuItem::action("Make Alias", file_ops::MakeAlias),
            ),
            Some(MenuItem::action("Make Symlink", file_ops::MakeSymlink)),
            Some(MenuItem::action("Compress", file_ops::Compress)),
            offered(
                CAPABILITIES.share,
                MenuItem::action("Share…", file_ops::Share),
            ),
            Some(MenuItem::action(
                "Reveal in Finder",
                file_ops::RevealInFinder,
            )),
            Some(MenuItem::separator()),
            Some(MenuItem::action(
                "Get Info",
                crate::actions::preview::GetInfo,
            )),
            offered(
                CAPABILITIES.quick_look,
                MenuItem::action("Quick Look", crate::actions::preview::QuickLook),
            ),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Close Tab", tabs::CloseTab)),
            Some(MenuItem::action("Move to Trash", file_ops::MoveToTrash)),
            Some(MenuItem::action(
                "Delete Immediately…",
                file_ops::DeleteImmediately,
            )),
            Some(MenuItem::action("Empty Trash…", file_ops::EmptyTrash)),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn edit_menu() -> Menu {
    Menu {
        name: "Edit".into(),
        items: vec![
            MenuItem::os_action("Undo", file_ops::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", file_ops::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", file_ops::CutFiles, OsAction::Cut),
            MenuItem::os_action("Copy", file_ops::CopyFiles, OsAction::Copy),
            MenuItem::os_action("Paste", file_ops::PasteFiles, OsAction::Paste),
            MenuItem::action("Move Item Here", file_ops::MovePastedFilesHere),
            MenuItem::action("Copy Path", file_ops::CopyPath),
            MenuItem::separator(),
            MenuItem::os_action("Select All", sel::SelectAll, OsAction::SelectAll),
        ],
    }
}

fn view_menu() -> Menu {
    Menu {
        name: "View".into(),
        items: vec![
            MenuItem::action("as List", view::ViewAsList),
            MenuItem::action("as Icons", view::ViewAsIcons),
            MenuItem::action("as Columns", view::ViewAsColumns),
            MenuItem::action("as Gallery", view::ViewAsGallery),
            MenuItem::separator(),
            MenuItem::submenu(Menu {
                name: "Sort By".into(),
                items: vec![
                    MenuItem::action("None", view::SortByNone),
                    MenuItem::action("Name", view::SortByName),
                    MenuItem::action("Kind", view::SortByKind),
                    MenuItem::action("Date Modified", view::SortByDateModified),
                    MenuItem::action("Date Created", view::SortByDateCreated),
                    MenuItem::action("Size", view::SortBySize),
                    MenuItem::separator(),
                    MenuItem::action("Keep Folders on Top", view::ToggleFoldersFirst),
                    MenuItem::action("Group by Kind", listing::ToggleGroupByKind),
                ],
            }),
            MenuItem::separator(),
            MenuItem::action("Search…", crate::actions::search::Search),
            MenuItem::action("Command Palette", crate::actions::search::TogglePalette),
            MenuItem::action("Filter Current Folder", crate::actions::search::OpenFilter),
            MenuItem::separator(),
            MenuItem::action("Show/Hide Hidden Files", view::ToggleHiddenFiles),
            MenuItem::action("Hide/Show Sidebar", view::ToggleSidebar),
            MenuItem::action("Show/Hide Preview", crate::actions::preview::TogglePreview),
            MenuItem::action(
                "Show/Hide Information",
                crate::actions::preview::ToggleInformation,
            ),
            MenuItem::action(
                "Show/Hide Terminal Bar",
                crate::actions::chrome::ToggleTerminalBar,
            ),
            MenuItem::separator(),
            MenuItem::action("Refresh", nav::Refresh),
        ],
    }
}

fn go_menu() -> Menu {
    Menu {
        name: "Go".into(),
        items: [
            Some(MenuItem::action("Back", nav::GoBack)),
            Some(MenuItem::action("Forward", nav::GoForward)),
            Some(MenuItem::action("Enclosing Folder", nav::GoToParent)),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Disk Usage", nav::GoDiskUsage)),
            Some(MenuItem::action("Duplicates", nav::GoDuplicates)),
            Some(MenuItem::action(
                "Find Files…",
                crate::actions::search::FindFiles,
            )),
            Some(MenuItem::action("Recents", nav::GoRecents)),
            Some(MenuItem::action("Home", nav::GoHome)),
            Some(MenuItem::action("Desktop", nav::GoDesktop)),
            Some(MenuItem::action("Documents", nav::GoDocuments)),
            Some(MenuItem::action("Downloads", nav::GoDownloads)),
            offered(
                StandardPlace::Applications.path().is_some(),
                MenuItem::action("Applications", nav::GoApplications),
            ),
            Some(MenuItem::action("Computer", nav::GoComputer)),
            Some(MenuItem::action("Trash", nav::GoTrash)),
            Some(MenuItem::separator()),
            Some(MenuItem::action("Go to Folder…", nav::GoToFolder)),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn window_menu() -> Menu {
    Menu {
        name: "Window".into(),
        items: vec![
            MenuItem::action("Minimize", app::Minimize),
            MenuItem::action("Zoom", app::Zoom),
            MenuItem::separator(),
            MenuItem::action("Show Next Tab", tabs::NextTab),
            MenuItem::action("Show Previous Tab", tabs::PreviousTab),
            MenuItem::action("Move Tab to Split View", tabs::SplitRight),
        ],
    }
}
