//! The macOS side of [`crate::sys`].

mod archive;
mod bulk;
mod files;
mod meta;
mod places;
mod process;
mod trash;
mod volumes;

pub use archive::{list_contents, unpack, zip_many, zip_one};
pub use bulk::read_dir_bulk;
pub use files::*;
pub use meta::*;
pub use places::{app_data_dir, home_dir, place_path, MOVIES_LABEL};
pub use process::{
    ask_group_to_stop, exit_signal, is_executable, kill_group, make_executable, own_process_group,
};
pub use trash::{current_folders, is_trash_folder, tidy_trash_entries};
pub use volumes::*;
