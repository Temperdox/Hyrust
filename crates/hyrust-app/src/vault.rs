//! Where saved credentials are kept: the operating system's own store for
//! them, not a file of ours.
//!
//! On Windows that is the Credential Manager (the same place Windows keeps
//! saved network and Git passwords): it encrypts what it is given with the
//! signed-in user's key, and other users of the computer cannot read it.
//! The app does no encrypting itself; it hands the secret to Windows and
//! asks for it back.
//!
//! Elsewhere there is no store wired up yet ([`AVAILABLE`] is false) and
//! the credential stays in `app.toml`, as before.

/// Whether this build has a store. Without one the settings file keeps
/// the credential.
pub const AVAILABLE: bool = cfg!(windows);

/// Keep `secret` under `name`, replacing what was there. False when it
/// could not be kept.
pub fn put(name: &str, secret: &str) -> bool {
    imp::put(name, secret)
}

/// The secret kept under `name`, if there is one.
pub fn get(name: &str) -> Option<String> {
    imp::get(name)
}

/// Remove what is kept under `name`. Nothing there is not an error.
pub fn forget(name: &str) {
    imp::forget(name);
}

#[cfg(windows)]
mod imp {
    use std::ptr;

    use windows_sys::Win32::Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn put(name: &str, secret: &str) -> bool {
        let mut target = wide(name);
        let mut user = wide("hyrust");
        let mut blob = secret.as_bytes().to_vec();
        let Ok(size) = u32::try_from(blob.len()) else { return false };
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: size,
            CredentialBlob: blob.as_mut_ptr(),
            // kept on this computer, for this user; not roamed to others
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: every pointer in `credential` is to a buffer that lives
        // until the call returns, and the strings end in a zero.
        unsafe { CredWriteW(&credential, 0) != 0 }
    }

    pub fn get(name: &str) -> Option<String> {
        let target = wide(name);
        let mut found: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: `target` ends in a zero; on success Windows sets `found`
        // to a credential it allocated, which is read and then freed with
        // `CredFree` before returning.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 || found.is_null() {
                return None;
            }
            let c = &*found;
            let bytes = if c.CredentialBlob.is_null() { &[][..] } else { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) };
            let secret = String::from_utf8(bytes.to_vec()).ok();
            CredFree(found.cast());
            secret
        }
    }

    pub fn forget(name: &str) {
        let target = wide(name);
        // SAFETY: `target` ends in a zero.
        unsafe {
            CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn put(_name: &str, _secret: &str) -> bool {
        false
    }

    pub fn get(_name: &str) -> Option<String> {
        None
    }

    pub fn forget(_name: &str) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_kept_given_back_and_forgotten() {
        // an entry of its own, removed again at the end
        let name = format!("Hyrust test:{}:{:?}", std::process::id(), std::time::SystemTime::now());
        assert_eq!(get(&name), None);
        assert!(put(&name, "not a real key"));
        assert_eq!(get(&name).as_deref(), Some("not a real key"));
        assert!(put(&name, "another"));
        assert_eq!(get(&name).as_deref(), Some("another"));
        forget(&name);
        assert_eq!(get(&name), None);
    }
}
