//! System keyring entries for the signed-in session and saved accounts.
//! Legacy publishing-key entries remain accessible for older clients.

use crate::{Error, Result};

const SERVICE: &str = "rustudio";
const API_KEY_USER: &str = "roblox-open-cloud-api-key";
/// Left behind by OAuth sign-in before the cookie session; removed on sight.
const OLD_OAUTH_USER: &str = "roblox-oauth-tokens";

#[cfg(not(target_os = "android"))]
fn entry(user: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, user)
        .map_err(|e| Error(format!("system keyring unavailable: {e}")))
}

/// The secret stored for `user` under service `rustudio`, if any. Raw
/// bytes, so Windows (which stores a password as UTF-16) fits twice as much.
#[cfg(all(not(test), not(target_os = "android")))]
pub(crate) fn load(user: &str) -> Result<Option<Vec<u8>>> {
    match entry(user)?.get_secret() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(all(not(test), not(target_os = "android")))]
pub(crate) fn save(user: &str, secret: &[u8]) -> Result<()> {
    entry(user)?.set_secret(secret)?;
    Ok(())
}

#[cfg(all(not(test), not(target_os = "android")))]
pub(crate) fn delete(user: &str) -> Result<()> {
    match entry(user)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

// Android has no login keyring (the keyring crate has no backend there), so
// secrets are files in the app's private internal storage, which no other app
// can read, with owner-only permissions. The folder is under XDG_STATE_HOME,
// which the Android entry points at the app's files folder.
#[cfg(all(not(test), target_os = "android"))]
mod android_files {
    use crate::{Error, Result};
    use std::path::PathBuf;

    fn dir() -> PathBuf {
        let base = std::env::var_os("XDG_STATE_HOME")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("rustudio-secrets")
    }

    fn path(user: &str) -> PathBuf {
        let hex: String = user.bytes().map(|b| format!("{b:02x}")).collect();
        dir().join(format!("{hex}.secret"))
    }

    pub fn load(user: &str) -> Result<Option<Vec<u8>>> {
        match std::fs::read(path(user)) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error(format!("secret store: {e}"))),
        }
    }

    pub fn save(user: &str, secret: &[u8]) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let d = dir();
        std::fs::create_dir_all(&d).map_err(|e| Error(format!("secret store: {e}")))?;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
        let p = path(user);
        let tmp = p.with_extension("part");
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| Error(format!("secret store: {e}")))?;
        f.write_all(secret).map_err(|e| Error(format!("secret store: {e}")))?;
        drop(f);
        std::fs::rename(&tmp, &p).map_err(|e| Error(format!("secret store: {e}")))
    }

    pub fn delete(user: &str) -> Result<()> {
        match std::fs::remove_file(path(user)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error(format!("secret store: {e}"))),
        }
    }
}

#[cfg(all(not(test), target_os = "android"))]
pub(crate) use android_files::{delete, load, save};

#[cfg(test)]
thread_local! {
    /// Tests keep the entries in memory (per test thread) instead of the
    /// person's keyring.
    static MEMORY: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>> =
        Default::default();
}

#[cfg(test)]
pub(crate) fn load(user: &str) -> Result<Option<Vec<u8>>> {
    Ok(MEMORY.with(|m| m.borrow().get(user).cloned()))
}

#[cfg(test)]
pub(crate) fn save(user: &str, secret: &[u8]) -> Result<()> {
    MEMORY.with(|m| m.borrow_mut().insert(user.to_string(), secret.to_vec()));
    Ok(())
}

#[cfg(test)]
pub(crate) fn delete(user: &str) -> Result<()> {
    MEMORY.with(|m| m.borrow_mut().remove(user));
    Ok(())
}

pub struct PublishKeyStore;

#[cfg(not(target_os = "android"))]
impl PublishKeyStore {
    fn entry(user: &str) -> Result<keyring::Entry> {
        entry(user)
    }

    pub fn save(key: &str) -> Result<()> {
        Self::entry(API_KEY_USER)?.set_password(key.trim())?;
        Ok(())
    }

    /// The saved publishing key, if any.
    pub fn load() -> Result<Option<String>> {
        match Self::entry(API_KEY_USER)?.get_password() {
            Ok(s) => Ok(Some(s).filter(|k| !k.trim().is_empty())),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn clear() -> Result<()> {
        match Self::entry(API_KEY_USER)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Deletes the OAuth tokens an older rustudio saved.
    pub fn forget_oauth_tokens() {
        if let Ok(e) = Self::entry(OLD_OAUTH_USER) {
            let _ = e.delete_credential();
        }
    }
}

#[cfg(target_os = "android")]
impl PublishKeyStore {
    pub fn save(key: &str) -> Result<()> {
        save(API_KEY_USER, key.trim().as_bytes())
    }

    /// The saved publishing key, if any.
    pub fn load() -> Result<Option<String>> {
        Ok(load(API_KEY_USER)?
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|k| !k.trim().is_empty()))
    }

    pub fn clear() -> Result<()> {
        delete(API_KEY_USER)
    }

    /// Deletes the OAuth tokens an older rustudio saved.
    pub fn forget_oauth_tokens() {
        let _ = delete(OLD_OAUTH_USER);
    }
}
