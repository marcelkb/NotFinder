//! Windows desktop integration, the counterpart of `nf-macos`: the same
//! modules and functions, so the app reaches either through its
//! `platform` module. What Windows doesn't offer yet is in
//! [`unsupported`] and switched off in [`CAPABILITIES`].
#![cfg(windows)]

pub mod files;
pub mod pasteboard;
mod recycle_bin;
mod unsupported;
pub mod workspace;

pub use nf_core::desktop::{Capabilities, IconPixels, ImagePixels};
pub use unsupported::{
    about, bitmap, cloud_helper, default_handler, dock_icon, drag, eject, file_meta, icons,
    image_props, media, open_with, pdf, quicklook, services, synthetic, thumbnail, tools,
};
pub use workspace::{is_package, open_path, reveal_in_finder};

pub use icons::icon_for_path;

/// What the app may offer on Windows today.
pub const CAPABILITIES: Capabilities = Capabilities {
    quick_look: false,
    thumbnails: false,
    file_icons: false,
    drag_out: false,
    open_with: false,
    share: false,
    finder_labels: false,
    aliases: false,
    eject: false,
    cloud_helper: false,
    default_folder_handler: false,
    desktop_picture: false,
    app_icon: false,
    about_panel: false,
};
