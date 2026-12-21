//! The Windows side of [`crate::sys`].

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
pub use trash::{
    current_folders, is_trash_folder, recycled_location, tidy_trash_entries, user_sid,
};
pub use volumes::*;

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

/// From this length on, a path needs the `\\?\` prefix (Win32 calls
/// without it stop at 260 characters; `std::fs` adds it the same way).
const LONG_PATH: usize = 248;

/// A path as a NUL-terminated UTF-16 string for the Win32 API, with the
/// `\\?\` prefix when it is long. Such a path is taken literally, so its
/// slashes become backslashes.
fn wide_path(path: &Path) -> Vec<u16> {
    let text = path.as_os_str().encode_wide();
    let mut out: Vec<u16> = if needs_prefix(path) {
        let unc = path.to_string_lossy().starts_with(r"\\");
        let (prefix, skip) = if unc { (r"\\?\UNC\", 2) } else { (r"\\?\", 0) };
        let slash = u16::from(b'/');
        let backslash = u16::from(b'\\');
        prefix
            .encode_utf16()
            .chain(
                text.skip(skip)
                    .map(|unit| if unit == slash { backslash } else { unit }),
            )
            .collect()
    } else {
        text.collect()
    };
    out.push(0);
    out
}

/// A long absolute path that doesn't carry the prefix yet.
fn needs_prefix(path: &Path) -> bool {
    path.as_os_str().len() >= LONG_PATH
        && path.is_absolute()
        && !path.to_string_lossy().starts_with(r"\\?\")
}

/// 100-nanosecond intervals between 1601-01-01 (FILETIME) and 1970-01-01.
const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;

/// A FILETIME value as seconds and nanoseconds since 1970.
fn unix_stamp(filetime: u64) -> (i64, i64) {
    let since_1970 = filetime as i64 - UNIX_EPOCH_AS_FILETIME as i64;
    (
        since_1970.div_euclid(10_000_000),
        since_1970.rem_euclid(10_000_000) * 100,
    )
}

#[cfg(test)]
mod tests;
