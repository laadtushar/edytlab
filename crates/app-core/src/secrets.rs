//! Where the core keeps secrets (ADR 0013, §3; the seam of ADR 0005).
//!
//! [`SecretStore`] is every slot the core reads or writes: the provider
//! settings `agent_settings` owns and the ChatGPT refresh token the sign-in
//! owns. A write fails with [`SecretError`], this crate's own type, so nothing
//! in the core names `keyring`: a hosted server's store (one per user)
//! answers with the same error without linking it.
//!
//! The core holds no real store and calls no `ai::keychain` function, whose
//! settings folder and cache are process-wide (ADR 0013 §1): the desktop
//! crate's `OsKeychain` is the OS keychain, and it hands it over through
//! [`crate::state::Workspace::with_secrets`]. A state built without one has
//! [`Unconfigured`], which refuses.

use ai::chatgpt::store::SecretStoreError;
use ai::keychain::{KeychainError, Persistence};

/// Why a secret could not be written or removed. Never carries a stored
/// value: it is built from the store's `Display`, which has none.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// The store cannot hold it. The keys, the sign-in and the ChatGPT token
    /// share one credential (#734), so the platform's size limit (Windows'
    /// Credential Manager) is about all of them, and the remedy is to remove
    /// one.
    #[error(
        "this does not fit in this system's credential store, which holds every saved key and \
         the sign-in together; if other keys are saved, removing one you do not use may make room"
    )]
    TooLong,
    /// Any other failure, in the store's own words.
    #[error("{0}")]
    Failed(String),
}

impl SecretError {
    /// An OS keychain failure, through `ai`'s own reading of it
    /// ([`SecretStoreError`]'s `From<keyring::Error>`, which keeps the
    /// `Display` text and never the `Debug`, which can carry the secret).
    pub fn from_os(error: impl Into<SecretStoreError>) -> Self {
        let error: SecretStoreError = error.into();
        error.into()
    }
}

impl From<SecretStoreError> for SecretError {
    fn from(error: SecretStoreError) -> Self {
        match error {
            SecretStoreError::TooLong => Self::TooLong,
            SecretStoreError::Unavailable(reason) => Self::Failed(reason),
        }
    }
}

/// The ChatGPT session's store (`ai::chatgpt::store::RefreshTokenStore`)
/// answers in `ai`'s type; this is the way back.
impl From<SecretError> for SecretStoreError {
    fn from(error: SecretError) -> Self {
        match error {
            SecretError::TooLong => Self::TooLong,
            SecretError::Failed(reason) => Self::Unavailable(reason),
        }
    }
}

/// Every slot the core touches (the keys, the ChatGPT sign-in's refresh
/// token, and the provider settings filed beside them; one map of slot name
/// to value, the shape of ADR 0009's single `secrets` item), as a trait so a
/// test can say where each write landed and what each read answers without
/// an OS keychain. The desktop's is `OsKeychain` (in the desktop crate, over
/// `ai::keychain`); [`Unconfigured`] is the one a state built without a store
/// has. A write fails with [`SecretError`], a read that must not pass for
/// "nothing stored" with `ai::keychain::KeychainError` (keyring-free text,
/// and whether access was refused), and a save says where it landed with
/// `ai::keychain::Persistence`.
pub trait SecretStore: Send + Sync {
    fn save_api_key(&self, provider: &str, key: &str) -> Result<Persistence, SecretError>;
    fn delete_api_key(&self, provider: &str) -> Result<(), SecretError>;
    fn save_active_provider(&self, provider: &str) -> Result<Persistence, SecretError>;
    fn save_base_url(&self, provider: &str, base_url: &str) -> Result<Persistence, SecretError>;
    fn delete_base_url(&self, provider: &str) -> Result<(), SecretError>;
    fn save_effort(&self, provider: &str, effort: ai::Effort) -> Result<Persistence, SecretError>;
    fn delete_effort(&self, provider: &str) -> Result<(), SecretError>;
    fn save_model(&self, provider: &str, model: &str) -> Result<Persistence, SecretError>;
    /// The ChatGPT sign-in's refresh token (`chatgpt_refresh_token`), which
    /// the sign-in owns (`chatgpt::KeychainTokenStore`), not a provider.
    fn save_chatgpt_refresh_token(&self, token: &str) -> Result<Persistence, SecretError>;
    fn delete_chatgpt_refresh_token(&self) -> Result<(), SecretError>;

    /// A read that cannot fail loudly: an unreadable slot is `None`.
    fn load_api_key(&self, provider: &str) -> Option<String>;
    fn load_base_url(&self, provider: &str) -> Option<String>;
    fn load_effort(&self, provider: &str) -> Option<ai::Effort>;

    /// A read where an unreadable keychain is an error and not `None`.
    fn try_load_active_provider(&self) -> Result<Option<String>, KeychainError>;
    fn try_load_api_key(&self, provider: &str) -> Result<Option<String>, KeychainError>;
    fn try_load_model(&self, provider: &str) -> Result<Option<String>, KeychainError>;
    fn try_load_base_url(&self, provider: &str) -> Result<Option<String>, KeychainError>;
    fn try_load_effort(&self, provider: &str) -> Result<Option<ai::Effort>, KeychainError>;
    fn try_load_chatgpt_refresh_token(&self) -> Result<Option<String>, KeychainError>;

    /// Where a secret saved now would end up: what `get_keychain_persistence`
    /// answers and the banner reads (#394).
    fn persistence(&self) -> Persistence;
}

/// Why [`Unconfigured`] refuses: the words every one of its answers carries.
pub const NO_SECRET_STORE: &str = "no secret store is configured for this program";

/// The store of a state that was given none ([`crate::state::Workspace::new`]):
/// it holds nothing and refuses every write and every read that must not pass
/// for "nothing stored", in [`NO_SECRET_STORE`]'s words. So a program built
/// on the core reaches no keychain, and no process-wide one, unless its host
/// hands it a store ([`crate::state::Workspace::with_secrets`]), and a save is
/// never reported as kept.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unconfigured;

impl Unconfigured {
    fn refused() -> SecretError {
        SecretError::Failed(NO_SECRET_STORE.to_string())
    }
    fn unreadable() -> KeychainError {
        KeychainError::new(NO_SECRET_STORE)
    }
}

impl SecretStore for Unconfigured {
    fn save_api_key(&self, _: &str, _: &str) -> Result<Persistence, SecretError> {
        Err(Self::refused())
    }
    fn delete_api_key(&self, _: &str) -> Result<(), SecretError> {
        Err(Self::refused())
    }
    fn save_active_provider(&self, _: &str) -> Result<Persistence, SecretError> {
        Err(Self::refused())
    }
    fn save_base_url(&self, _: &str, _: &str) -> Result<Persistence, SecretError> {
        Err(Self::refused())
    }
    fn delete_base_url(&self, _: &str) -> Result<(), SecretError> {
        Err(Self::refused())
    }
    fn save_effort(&self, _: &str, _: ai::Effort) -> Result<Persistence, SecretError> {
        Err(Self::refused())
    }
    fn delete_effort(&self, _: &str) -> Result<(), SecretError> {
        Err(Self::refused())
    }
    fn save_model(&self, _: &str, _: &str) -> Result<Persistence, SecretError> {
        Err(Self::refused())
    }
    fn save_chatgpt_refresh_token(&self, _: &str) -> Result<Persistence, SecretError> {
        Err(Self::refused())
    }
    fn delete_chatgpt_refresh_token(&self) -> Result<(), SecretError> {
        Err(Self::refused())
    }
    fn load_api_key(&self, _: &str) -> Option<String> {
        None
    }
    fn load_base_url(&self, _: &str) -> Option<String> {
        None
    }
    fn load_effort(&self, _: &str) -> Option<ai::Effort> {
        None
    }
    fn try_load_active_provider(&self) -> Result<Option<String>, KeychainError> {
        Err(Self::unreadable())
    }
    fn try_load_api_key(&self, _: &str) -> Result<Option<String>, KeychainError> {
        Err(Self::unreadable())
    }
    fn try_load_model(&self, _: &str) -> Result<Option<String>, KeychainError> {
        Err(Self::unreadable())
    }
    fn try_load_base_url(&self, _: &str) -> Result<Option<String>, KeychainError> {
        Err(Self::unreadable())
    }
    fn try_load_effort(&self, _: &str) -> Result<Option<ai::Effort>, KeychainError> {
        Err(Self::unreadable())
    }
    fn try_load_chatgpt_refresh_token(&self) -> Result<Option<String>, KeychainError> {
        Err(Self::unreadable())
    }
    /// Nothing is kept at all, so never `Durable`.
    fn persistence(&self) -> Persistence {
        Persistence::SessionOnly {
            reason: NO_SECRET_STORE.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window's words come from here, so a size failure says what may
    /// make room and any other failure is passed on as the store gave it.
    #[test]
    fn a_store_failure_keeps_its_words_both_ways() {
        let too_long = SecretError::from(SecretStoreError::TooLong);
        assert_eq!(too_long, SecretError::TooLong);
        assert!(too_long.to_string().contains("may make room"));
        assert_eq!(SecretStoreError::from(too_long), SecretStoreError::TooLong);

        let locked = SecretError::from(SecretStoreError::Unavailable("locked".into()));
        assert_eq!(locked.to_string(), "locked");
        assert_eq!(
            SecretStoreError::from(locked),
            SecretStoreError::Unavailable("locked".into())
        );
    }

    /// A state given no store reaches none: every write and every read that
    /// must not pass for "nothing stored" is refused, in words that name no
    /// value, and nothing is ever reported as kept.
    #[test]
    fn a_state_with_no_store_refuses_every_write_and_strict_read() {
        let none = Unconfigured;
        let refused = SecretError::Failed(NO_SECRET_STORE.to_string());
        assert_eq!(none.save_api_key("openai", "k"), Err(refused.clone()));
        assert_eq!(none.delete_api_key("openai"), Err(refused.clone()));
        assert_eq!(none.save_active_provider("openai"), Err(refused.clone()));
        assert_eq!(
            none.save_base_url("openai", "http://x"),
            Err(refused.clone())
        );
        assert_eq!(none.delete_base_url("openai"), Err(refused.clone()));
        assert_eq!(
            none.save_effort("anthropic", ai::Effort::High),
            Err(refused.clone())
        );
        assert_eq!(none.delete_effort("anthropic"), Err(refused.clone()));
        assert_eq!(none.save_model("openai", "m"), Err(refused.clone()));
        assert_eq!(none.save_chatgpt_refresh_token("RT"), Err(refused.clone()));
        assert_eq!(none.delete_chatgpt_refresh_token(), Err(refused));

        assert_eq!(none.load_api_key("openai"), None);
        assert_eq!(none.load_base_url("openai"), None);
        assert_eq!(none.load_effort("anthropic"), None);

        let unreadable = KeychainError::new(NO_SECRET_STORE);
        assert_eq!(none.try_load_active_provider(), Err(unreadable.clone()));
        assert_eq!(none.try_load_api_key("openai"), Err(unreadable.clone()));
        assert_eq!(none.try_load_model("openai"), Err(unreadable.clone()));
        assert_eq!(none.try_load_base_url("openai"), Err(unreadable.clone()));
        assert_eq!(none.try_load_effort("anthropic"), Err(unreadable.clone()));
        assert_eq!(none.try_load_chatgpt_refresh_token(), Err(unreadable));
        // A refusal is not access denied: it is no store, not a locked one,
        // so a caller reading several slots is not told the user declined.
        assert!(!none
            .try_load_api_key("openai")
            .unwrap_err()
            .is_access_denied());

        assert!(matches!(
            none.persistence(),
            Persistence::SessionOnly { reason } if reason == NO_SECRET_STORE
        ));
    }

    /// The text the window shows for a failed write is `CommandError`'s
    /// `keychain error: ` and the store's words, for both kinds.
    #[test]
    fn a_failed_write_reaches_the_window_in_the_stores_words() {
        use crate::error::CommandError;
        assert_eq!(
            CommandError::from(SecretError::Failed("the store is gone".into())).to_string(),
            "keychain error: the store is gone"
        );
        let too_long = CommandError::from(SecretError::TooLong).to_string();
        assert!(
            too_long.starts_with("keychain error: this does not fit"),
            "{too_long}"
        );
    }
}
