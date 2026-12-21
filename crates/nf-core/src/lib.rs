//! NotFinder core: everything about files and folders that does not need a UI.
//!
//! Keep modules small and focused (see docs/ARCHITECTURE.md). Every module
//! here must be unit-testable without a window.

pub mod archive;
pub mod cloud;
pub mod date_group;
pub mod desktop;
pub mod dir_size;
pub mod disk_usage;
pub mod duplicates;
pub mod entry;
pub mod flat;
pub mod format;
pub mod group;
pub mod icon_key;
pub mod info;
pub mod kind;
pub mod listing;
pub mod media;
pub mod natural;
pub mod ops;
pub mod package;
pub mod places;
pub mod privacy;
pub mod sort;
pub mod space;
pub mod subfolders;
pub mod sys;
pub mod text_sniff;
pub mod trash;
pub mod vfs;
pub mod volumes;
pub mod watch;

pub use entry::Entry;
pub use listing::{list_dir, list_names, ListError};
pub use sort::{arrange, Arrangement, SortDirection, SortKey, SortSpec};
