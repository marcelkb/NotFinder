//! The login Keychain: one generic-password item per server, service
//! [`SERVICE`], account = the server identity, through the Security
//! framework.

use std::io;

use security_framework::passwords;

use super::SERVICE;

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// Store (or replace) the password of `identity`.
pub fn save_password(identity: &str, password: &str) -> io::Result<()> {
    passwords::set_generic_password(SERVICE, identity, password.as_bytes()).map_err(to_io)
}

/// The stored password of `identity`, if there is one.
pub fn password(identity: &str) -> io::Result<Option<String>> {
    match passwords::get_generic_password(SERVICE, identity) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        Err(e) => Err(to_io(e)),
    }
}

/// Whether a password is stored for `identity`.
pub fn has_password(identity: &str) -> bool {
    matches!(password(identity), Ok(Some(_)))
}

/// Forget the password of `identity` (nothing stored is fine).
pub fn delete_password(identity: &str) -> io::Result<()> {
    match passwords::delete_generic_password(SERVICE, identity) {
        Err(e) if e.code() != NOT_FOUND => Err(to_io(e)),
        _ => Ok(()),
    }
}

fn to_io(e: security_framework::base::Error) -> io::Error {
    io::Error::other(format!("Keychain: {e}"))
}
