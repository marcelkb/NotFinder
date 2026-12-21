//! The Windows Credential Manager: one generic credential per server,
//! named `<SERVICE>/<identity>`, kept on this computer for this user.

use std::io;

use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};

use super::SERVICE;

fn target(identity: &str) -> Vec<u16> {
    format!("{SERVICE}/{identity}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

fn not_found(err: &io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_NOT_FOUND as i32)
}

/// Store (or replace) the password of `identity`.
pub fn save_password(identity: &str, password: &str) -> io::Result<()> {
    let mut name = target(identity);
    let mut secret = password.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        CredentialBlobSize: secret.len() as u32,
        CredentialBlob: secret.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: the name and the secret outlive the call.
    let ok = unsafe { CredWriteW(&credential, 0) };
    secret.fill(0);
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The stored password of `identity`, if there is one.
pub fn password(identity: &str) -> io::Result<Option<String>> {
    let name = target(identity);
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: a valid name and a valid out-parameter; freed below.
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) } == 0 {
        let err = io::Error::last_os_error();
        return if not_found(&err) { Ok(None) } else { Err(err) };
    }
    // SAFETY: CredReadW filled `found`; its blob has the size it gives.
    let password = unsafe {
        let credential = &*found;
        let bytes = std::slice::from_raw_parts(
            credential.CredentialBlob,
            credential.CredentialBlobSize as usize,
        );
        String::from_utf8_lossy(bytes).into_owned()
    };
    // SAFETY: allocated by CredReadW.
    unsafe { CredFree(found.cast()) };
    Ok(Some(password))
}

/// Whether a password is stored for `identity`.
pub fn has_password(identity: &str) -> bool {
    matches!(password(identity), Ok(Some(_)))
}

/// Forget the password of `identity` (nothing stored is fine).
pub fn delete_password(identity: &str) -> io::Result<()> {
    let name = target(identity);
    // SAFETY: a valid NUL-terminated name.
    if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let err = io::Error::last_os_error();
        if !not_found(&err) {
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_saved_read_and_forgotten() {
        let identity = format!("nf-test-{}@example.invalid", std::process::id());
        assert_eq!(password(&identity).unwrap(), None);
        save_password(&identity, "sésame").unwrap();
        assert_eq!(password(&identity).unwrap().as_deref(), Some("sésame"));
        assert!(has_password(&identity));
        delete_password(&identity).unwrap();
        assert!(!has_password(&identity));
        delete_password(&identity).unwrap();
    }
}
