//! Provider settings and secrets: the words every store speaks, and the OS
//! keychain itself.
//!
//! [`Persistence`], [`KeychainError`] and [`SETTINGS_FILE`] are always here:
//! they are the vocabulary of `app_core::secrets::SecretStore`, which a hosted
//! server implements without an OS keychain (ADR 0013 §3).
//!
//! The OS keychain (`os.rs`: the `secrets` item, the settings file, and every
//! `load_*`, `save_*` and `delete_*` function) is behind the `os-keychain`
//! feature, on by default. `edytlab-server` builds `ai` without it, so the
//! server links no `keyring` (ADR 0013, "How we will know").

#[cfg(feature = "os-keychain")]
mod os;
#[cfg(feature = "os-keychain")]
pub use os::*;

/// The settings file's name, inside the directory `set_settings_dir` was
/// given.
pub const SETTINGS_FILE: &str = "provider-settings.json";

/// Where the values written now will end up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Persistence {
    /// The platform's own store: the login keychain, Credential Manager,
    /// or a Secret Service on Linux; or, for a setting, the settings file.
    /// Survives a reboot.
    Durable,
    /// Linux with no Secret Service to talk to, so a secret sits in the
    /// kernel keyring. It lasts until the machine restarts.
    SessionOnly {
        /// Why the Secret Service could not be used, as `keyring`
        /// words it. Never contains a stored value.
        reason: String,
    },
}

/// The keychain could not be read, which is not the same as "nothing is
/// stored": a locked store, a refused prompt or a broken service all
/// land here.
///
/// Holds only the text of the underlying error, never the error itself:
/// `keyring::Error`'s `Debug` output can carry the secret bytes
/// (`BadEncoding`), and this type is `Debug` and ends up in logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeychainError {
    reason: String,
    access_denied: bool,
}

impl KeychainError {
    /// An error with the given human-readable reason.
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            access_denied: false,
        }
    }

    /// An error for a store that is there but refused access: locked,
    /// or an unlock prompt that was dismissed.
    pub fn access_denied(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            access_denied: true,
        }
    }

    /// The reason alone, without the "could not be read" prefix.
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Whether the store refused access (locked, or a dismissed unlock
    /// prompt) rather than failing for one slot's sake. Every further
    /// read would be refused the same way, and on a desktop each one
    /// raises its own unlock prompt, so a caller reading several slots
    /// in a row stops at the first of these.
    pub fn is_access_denied(&self) -> bool {
        self.access_denied
    }
}

impl std::fmt::Display for KeychainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the system keychain could not be read: {}", self.reason)
    }
}

impl std::error::Error for KeychainError {}

#[cfg(feature = "os-keychain")]
impl From<keyring::Error> for KeychainError {
    /// Built from `Display` only. `Debug` would include the bytes of an
    /// undecodable value.
    fn from(e: keyring::Error) -> Self {
        Self {
            reason: e.to_string(),
            access_denied: matches!(e, keyring::Error::NoStorageAccess(_)),
        }
    }
}
