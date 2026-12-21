//! The macOS side of [`crate::sys`].

mod bulk;
mod files;
mod meta;
mod places;
mod trash;
mod volumes;

pub use bulk::read_dir_bulk;
pub use files::*;
pub use meta::*;
pub use places::{home_dir, place_path, MOVIES_LABEL};
pub use trash::{current_folders, is_trash_folder, tidy_trash_entries};
pub use volumes::*;
