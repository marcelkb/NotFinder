//! The desktop integration of the platform the app runs on: `nf-macos` on
//! macOS, `nf-win` on Windows. Both offer the same modules and functions,
//! so the rest of the app calls `platform::…` and has no `cfg` of its own.

#[cfg(target_os = "macos")]
pub use nf_macos::*;
#[cfg(windows)]
pub use nf_win::*;
