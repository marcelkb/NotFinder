//! Every macOS- or Windows-specific line of nf-core lives below this
//! folder, in `macos/` or `windows/`; this file only picks one. Both offer
//! the same functions, so the rest of the crate has no `cfg` of its own.
//! Callers in the engine reach them through `ops::sys`.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
