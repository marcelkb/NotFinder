//! Safe wrappers around macOS APIs. No UI code. See docs/ARCHITECTURE.md.

pub mod about;
pub mod bitmap;
pub mod cloud_helper;
pub mod default_handler;
pub mod dock_icon;
pub mod drag;
pub mod eject;
pub mod file_meta;
pub mod files;
pub mod icons;
pub mod image_props;
pub mod media;
pub mod open_with;
pub mod pasteboard;
pub mod pdf;
pub mod quicklook;
pub mod services;
pub mod synthetic;
pub mod thumbnail;
pub mod tools;
pub mod workspace;

pub use bitmap::ImagePixels;
pub use icons::{icon_for_path, IconPixels};
pub use workspace::{is_package, open_path, reveal_in_finder};

/// Every desktop feature is available on macOS.
pub const CAPABILITIES: nf_core::desktop::Capabilities = nf_core::desktop::Capabilities {
    quick_look: true,
    thumbnails: true,
    file_icons: true,
    drag_out: true,
    open_with: true,
    share: true,
    finder_labels: true,
    aliases: true,
    eject: true,
    cloud_helper: true,
    default_folder_handler: true,
    desktop_picture: true,
    app_icon: true,
    about_panel: true,
};
