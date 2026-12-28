//! `save_provider_settings` over Tauri's mock IPC, with an in-memory keychain:
//! a save that goes through answers `{ persistent, reason }` once, under the
//! bridge's argument names.
//!
//! This was a unit test in `agent_settings.rs`. That module moved into the
//! Tauri-free `app-core` crate (ADR 0012), which cannot build a mock app, so
//! the test lives next to the command it drives. The fake keychain is the one
//! the module's own tests use, cut down to what this test reads.
//!
//! Windows: gated like `commands_mock.rs`, for the same WebView2 reason.

#![cfg(not(target_os = "windows"))]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use app_core::secrets::{SecretError, SecretStore};
use edytlab_desktop_lib::state::Workspace;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::INVOKE_KEY;
use tauri::webview::InvokeRequest;

use ai::keychain::{KeychainError, Persistence};

/// An in-memory keychain: it answers each save as told, records what was
/// written, and answers reads from what it was given. A save of a name in
/// `session_only` falls back to the kernel keyring, with the reason
/// `no secret service for <what>`.
#[derive(Default)]
struct FakeKeychain {
    session_only: Vec<&'static str>,
    wrote: Mutex<Vec<String>>,
    keys: Mutex<HashMap<String, String>>,
    base_urls: Mutex<HashMap<String, String>>,
    efforts: Mutex<HashMap<String, ai::Effort>>,
}

impl FakeKeychain {
    fn saving_session_only(what: &[&'static str]) -> Self {
        Self {
            session_only: what.to_vec(),
            ..Self::default()
        }
    }

    fn save(&self, what: &'static str) -> Result<Persistence, SecretError> {
        self.wrote.lock().unwrap().push(format!("save {what}"));
        Ok(if self.session_only.contains(&what) {
            Persistence::SessionOnly {
                reason: format!("no secret service for {what}"),
            }
        } else {
            Persistence::Durable
        })
    }

    fn clear(&self, what: &'static str) -> Result<(), SecretError> {
        self.wrote.lock().unwrap().push(format!("clear {what}"));
        Ok(())
    }

    fn wrote(&self) -> Vec<String> {
        self.wrote.lock().unwrap().clone()
    }
}

impl SecretStore for FakeKeychain {
    fn save_api_key(&self, p: &str, k: &str) -> Result<Persistence, SecretError> {
        let at = self.save("api_key")?;
        self.keys.lock().unwrap().insert(p.into(), k.into());
        Ok(at)
    }
    fn delete_api_key(&self, p: &str) -> Result<(), SecretError> {
        self.keys.lock().unwrap().remove(p);
        self.clear("api_key")
    }
    fn save_active_provider(&self, _: &str) -> Result<Persistence, SecretError> {
        self.save("active_provider")
    }
    fn save_base_url(&self, p: &str, url: &str) -> Result<Persistence, SecretError> {
        let at = self.save("base_url")?;
        self.base_urls.lock().unwrap().insert(p.into(), url.into());
        Ok(at)
    }
    fn delete_base_url(&self, p: &str) -> Result<(), SecretError> {
        self.base_urls.lock().unwrap().remove(p);
        self.clear("base_url")
    }
    fn save_effort(&self, p: &str, level: ai::Effort) -> Result<Persistence, SecretError> {
        let at = self.save("effort")?;
        self.efforts.lock().unwrap().insert(p.into(), level);
        Ok(at)
    }
    fn delete_effort(&self, p: &str) -> Result<(), SecretError> {
        self.efforts.lock().unwrap().remove(p);
        self.clear("effort")
    }
    fn save_model(&self, _: &str, _: &str) -> Result<Persistence, SecretError> {
        self.save("model")
    }
    fn load_api_key(&self, p: &str) -> Option<String> {
        self.keys.lock().unwrap().get(p).cloned()
    }
    fn load_base_url(&self, p: &str) -> Option<String> {
        self.base_urls.lock().unwrap().get(p).cloned()
    }
    fn load_effort(&self, p: &str) -> Option<ai::Effort> {
        self.efforts.lock().unwrap().get(p).copied()
    }
    fn try_load_active_provider(&self) -> Result<Option<String>, KeychainError> {
        Ok(None)
    }
    fn try_load_api_key(&self, p: &str) -> Result<Option<String>, KeychainError> {
        Ok(self.load_api_key(p))
    }
    fn try_load_model(&self, _: &str) -> Result<Option<String>, KeychainError> {
        Ok(None)
    }
    fn try_load_base_url(&self, p: &str) -> Result<Option<String>, KeychainError> {
        Ok(self.load_base_url(p))
    }
    fn try_load_effort(&self, p: &str) -> Result<Option<ai::Effort>, KeychainError> {
        Ok(self.load_effort(p))
    }
    fn save_chatgpt_refresh_token(&self, _: &str) -> Result<Persistence, SecretError> {
        self.save("chatgpt_refresh_token")
    }
    fn delete_chatgpt_refresh_token(&self) -> Result<(), SecretError> {
        self.clear("chatgpt_refresh_token")
    }
    fn try_load_chatgpt_refresh_token(&self) -> Result<Option<String>, KeychainError> {
        Ok(None)
    }
    /// Session-only when any save is, as the kernel keyring is for all.
    fn persistence(&self) -> Persistence {
        match self.session_only.first() {
            Some(what) => Persistence::SessionOnly {
                reason: format!("no secret service for {what}"),
            },
            None => Persistence::Durable,
        }
    }
}

/// A state whose secrets are in `keychain`, with nothing else set up: the
/// seam `lib.rs::run` hands the OS keychain through.
fn state_over(keychain: &Arc<FakeKeychain>) -> Workspace {
    Workspace::with_secrets(keychain.clone())
}

#[test]
fn save_provider_settings_answers_once_over_ipc() {
    let keychain = Arc::new(FakeKeychain::saving_session_only(&["effort"]));
    let app = tauri::test::mock_builder()
        .manage(state_over(&keychain))
        .invoke_handler(tauri::generate_handler![
            edytlab_desktop_lib::commands::save_provider_settings
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .expect("mock app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
        .build()
        .expect("webview");
    let request = |body: serde_json::Value| InvokeRequest {
        cmd: "save_provider_settings".into(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: "tauri://localhost".parse().unwrap(),
        body: InvokeBody::Json(body),
        headers: tauri::http::HeaderMap::default(),
        invoke_key: INVOKE_KEY.to_string(),
    };
    let err = tauri::test::get_ipc_response(&webview, request(serde_json::json!({ "key": "k" })))
        .expect_err("no provider");
    let text = err.as_str().unwrap_or_default().to_string();
    assert!(text.contains("provider"), "{text}");
    let err = tauri::test::get_ipc_response(
        &webview,
        request(serde_json::json!({ "provider": "nonsense" })),
    )
    .expect_err("no such provider");
    let text = err.as_str().unwrap_or_default().to_string();
    assert!(text.contains("unsupported"), "{text}");
    let answer = tauri::test::get_ipc_response(
        &webview,
        request(serde_json::json!({
            "provider": "anthropic",
            "key": "sk-test",
            "model": "claude-opus-5",
            "baseUrl": "",
            "effort": "high",
        })),
    )
    .expect("saved")
    .deserialize::<serde_json::Value>()
    .expect("json");
    assert_eq!(
        answer,
        serde_json::json!({ "persistent": false, "reason": "no secret service for effort" })
    );
    assert_eq!(
        keychain.wrote(),
        [
            "save api_key",
            "clear base_url",
            "save effort",
            "save active_provider",
            "save model"
        ]
    );
}

/// `get_keychain_persistence` asks the state's store, not `ai::keychain`
/// (ADR 0013, §3): the banner reads what the store the program was given
/// says, under the bridge's field names.
#[test]
fn get_keychain_persistence_answers_from_the_states_store_over_ipc() {
    let keychain = Arc::new(FakeKeychain::saving_session_only(&["api_key"]));
    let app = tauri::test::mock_builder()
        .manage(state_over(&keychain))
        .invoke_handler(tauri::generate_handler![
            edytlab_desktop_lib::commands::get_keychain_persistence
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .expect("mock app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
        .build()
        .expect("webview");
    let answer = tauri::test::get_ipc_response(
        &webview,
        InvokeRequest {
            cmd: "get_keychain_persistence".into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(),
            body: InvokeBody::Json(serde_json::json!({})),
            headers: tauri::http::HeaderMap::default(),
            invoke_key: INVOKE_KEY.to_string(),
        },
    )
    .expect("answered")
    .deserialize::<serde_json::Value>()
    .expect("json");
    assert_eq!(
        answer,
        serde_json::json!({ "persistent": false, "reason": "no secret service for api_key" })
    );
}
