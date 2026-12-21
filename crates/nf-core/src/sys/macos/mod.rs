//! The macOS side of [`crate::sys`].

mod bulk;
mod files;
mod meta;
mod trash;
mod volumes;

pub use bulk::read_dir_bulk;
pub use files::*;
pub use meta::*;
pub use trash::{current_folders, is_trash_folder, tidy_trash_entries};
pub use volumes::*;
