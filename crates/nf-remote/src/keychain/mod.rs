//! SFTP passwords in the system's password store: the login Keychain on
//! macOS, the Credential Manager on Windows. One item per server, named
//! after [`SERVICE`] and the server identity. A password is never put on a
//! command line or written to disk.
//!
//! Both sides offer `save_password`, `password`, `has_password` and
//! `delete_password`; this file only picks one.

/// The service name of NotFinder's SFTP passwords.
pub const SERVICE: &str = "NotFinder SFTP";

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
