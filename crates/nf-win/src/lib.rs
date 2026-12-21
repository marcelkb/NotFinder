//! Windows desktop integration, the counterpart of `nf-macos`: the same
//! modules and functions, so the app reaches either through its
//! `platform` module. What Windows doesn't offer yet is in
//! [`unsupported`] and switched off in [`CAPABILITIES`].
#![cfg(windows)]

pub mod files;
pub mod icons;
pub mod pasteboard;
pub mod thumbnail;
mod unsupported;
pub mod workspace;

pub use nf_core::desktop::{Capabilities, IconPixels, ImagePixels};
pub use unsupported::{
    about, bitmap, cloud_helper, default_handler, dock_icon, drag, eject, file_meta, image_props,
    media, open_with, pdf, quicklook, services, synthetic, tools,
};
pub use workspace::{is_package, open_path, reveal_in_finder};

pub use icons::icon_for_path;

/// What the app may offer on Windows today.
pub const CAPABILITIES: Capabilities = Capabilities::NONE;
