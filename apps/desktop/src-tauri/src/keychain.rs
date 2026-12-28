//! The desktop's secret store: the OS keychain and the settings file beside
//! it, through `ai::keychain` (ADR 0009; ADR 0013 §3).
//!
//! The core takes it as a [`SecretStore`] (`Workspace::with_secrets` in
//! `lib.rs::run`) and calls no `ai::keychain` function itself, so the
//! process-wide settings folder and cache that module keeps are the
//! desktop's alone. `keyring::Error` becomes the core's [`SecretError`] here,
//! once per write, through [`SecretError::from_os`].

use ai::keychain::{KeychainError, Persistence};
use app_core::secrets::{SecretError, SecretStore};

/// The OS keychain and the settings file beside it (`ai::keychain`).
pub struct OsKeychain;

impl SecretStore for OsKeychain {
    fn save_api_key(&self, provider: &str, key: &str) -> Result<Persistence, SecretError> {
        ai::keychain::save_api_key(provider, key).map_err(SecretError::from_os)
    }
    fn delete_api_key(&self, provider: &str) -> Result<(), SecretError> {
        ai::keychain::delete_api_key(provider).map_err(SecretError::from_os)
    }
    fn save_active_provider(&self, provider: &str) -> Result<Persistence, SecretError> {
        ai::keychain::save_active_provider(provider).map_err(SecretError::from_os)
    }
    fn save_base_url(&self, provider: &str, base_url: &str) -> Result<Persistence, SecretError> {
        ai::keychain::save_base_url(provider, base_url).map_err(SecretError::from_os)
    }
    fn delete_base_url(&self, provider: &str) -> Result<(), SecretError> {
        ai::keychain::delete_base_url(provider).map_err(SecretError::from_os)
    }
    fn save_effort(&self, provider: &str, effort: ai::Effort) -> Result<Persistence, SecretError> {
        ai::keychain::save_effort(provider, effort).map_err(SecretError::from_os)
    }
    fn delete_effort(&self, provider: &str) -> Result<(), SecretError> {
        ai::keychain::delete_effort(provider).map_err(SecretError::from_os)
    }
    fn save_model(&self, provider: &str, model: &str) -> Result<Persistence, SecretError> {
        ai::keychain::save_model(provider, model).map_err(SecretError::from_os)
    }
    fn save_chatgpt_refresh_token(&self, token: &str) -> Result<Persistence, SecretError> {
        ai::keychain::save_chatgpt_refresh_token(token).map_err(SecretError::from_os)
    }
    fn delete_chatgpt_refresh_token(&self) -> Result<(), SecretError> {
        ai::keychain::delete_chatgpt_refresh_token().map_err(SecretError::from_os)
    }
    fn load_api_key(&self, provider: &str) -> Option<String> {
        ai::keychain::load_api_key(provider)
    }
    fn load_base_url(&self, provider: &str) -> Option<String> {
        ai::keychain::load_base_url(provider)
    }
    fn load_effort(&self, provider: &str) -> Option<ai::Effort> {
        ai::keychain::load_effort(provider)
    }
    fn try_load_active_provider(&self) -> Result<Option<String>, KeychainError> {
        ai::keychain::try_load_active_provider()
    }
    fn try_load_api_key(&self, provider: &str) -> Result<Option<String>, KeychainError> {
        ai::keychain::try_load_api_key(provider)
    }
    fn try_load_model(&self, provider: &str) -> Result<Option<String>, KeychainError> {
        ai::keychain::try_load_model(provider)
    }
    fn try_load_base_url(&self, provider: &str) -> Result<Option<String>, KeychainError> {
        ai::keychain::try_load_base_url(provider)
    }
    fn try_load_effort(&self, provider: &str) -> Result<Option<ai::Effort>, KeychainError> {
        ai::keychain::try_load_effort(provider)
    }
    fn try_load_chatgpt_refresh_token(&self) -> Result<Option<String>, KeychainError> {
        ai::keychain::try_load_chatgpt_refresh_token()
    }
    fn persistence(&self) -> Persistence {
        ai::keychain::persistence()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real store, in a process that registered no settings folder (no
    /// test in this crate does; `lib.rs`'s `setup` is the only caller): every
    /// `ai::keychain` call then fails without touching a file or the OS
    /// keychain (ADR 0009), and `OsKeychain` passes each answer on, writes as
    /// the core's `SecretError`.
    #[test]
    fn the_os_keychain_passes_ai_keychain_through() {
        assert!(ai::keychain::settings_dir().is_none(), "precondition");
        let os = OsKeychain;
        assert!(os.save_api_key("openai", "k").is_err());
        assert!(os.delete_api_key("openai").is_err());
        assert!(os.save_active_provider("openai").is_err());
        assert!(os.save_base_url("openai", "http://x").is_err());
        assert!(os.delete_base_url("openai").is_err());
        assert!(os.save_effort("anthropic", ai::Effort::High).is_err());
        assert!(os.delete_effort("anthropic").is_err());
        assert!(os.save_model("openai", "m").is_err());
        assert!(os.save_chatgpt_refresh_token("RT").is_err());
        assert!(os.delete_chatgpt_refresh_token().is_err());
        assert_eq!(os.load_api_key("openai"), None);
        assert_eq!(os.load_base_url("openai"), None);
        assert_eq!(os.load_effort("anthropic"), None);
        assert!(os.try_load_active_provider().is_err());
        assert!(os.try_load_api_key("openai").is_err());
        assert!(os.try_load_model("openai").is_err());
        assert!(os.try_load_base_url("openai").is_err());
        assert!(os.try_load_effort("anthropic").is_err());
        assert!(os.try_load_chatgpt_refresh_token().is_err());
    }

    /// `keyring`'s size limit and every other failure keep the words the
    /// window has always shown, through the one conversion.
    #[test]
    fn a_keyring_failure_becomes_the_cores_error_once() {
        assert_eq!(
            SecretError::from_os(keyring::Error::TooLong("password".into(), 2560)),
            SecretError::TooLong
        );
        assert_eq!(
            SecretError::from_os(keyring::Error::NoEntry),
            SecretError::Failed(keyring::Error::NoEntry.to_string())
        );
    }
}
