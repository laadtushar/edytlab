//! Each user's API keys through the registry (#1185): saved through the
//! core's own `save_provider_settings` body, kept across eviction, invisible
//! to another user, and only ever answered as a yes or no.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use app_core::agent_settings::{self, SettingsChange};
use base64::Engine;
use web_server::registry::{DataRoot, Limits};
use web_server::secrets::{MasterKeys, Secrets, SecretsBackend, SECRETS_FILE};
use web_server::WorkspaceRegistry;

const KEY: &str = "edytlab-registry-test-key-0123456789";

fn master(fill: u8) -> MasterKeys {
    let line = format!(
        "k1 {}",
        base64::engine::general_purpose::STANDARD.encode([fill; 32])
    );
    MasterKeys::parse(Path::new("keys"), &line).unwrap()
}

fn registry(root: &Path, fill: u8) -> WorkspaceRegistry {
    let limits = Limits {
        idle_ttl: Duration::ZERO,
        max_workspaces_per_process: 4,
        quota_bytes: None,
        ..Limits::default()
    };
    WorkspaceRegistry::new(limits, Some(DataRoot::new(root)))
        .with_secrets(Arc::new(Secrets::new(SecretsBackend::Sealed(master(fill)))))
}

fn anthropic_with_key() -> SettingsChange {
    SettingsChange {
        provider: "anthropic".into(),
        key: Some(KEY.into()),
        ..SettingsChange::default()
    }
}

#[tokio::test]
async fn a_users_key_survives_eviction_and_no_one_else_sees_it() {
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), 1);

    let alice = reg.lease("alice").unwrap();
    let saved = agent_settings::save(alice.workspace(), anthropic_with_key()).await;
    assert!(saved.is_ok(), "{saved:?}");
    assert_eq!(
        agent_settings::has_api_key_for(alice.workspace(), "anthropic").await,
        Ok(true)
    );
    drop(alice);

    // Bob shares the process, not the keys.
    let bob = reg.lease("bob").unwrap();
    assert_eq!(
        agent_settings::has_api_key_for(bob.workspace(), "anthropic").await,
        Ok(false)
    );
    drop(bob);

    // Alice's workspace is evicted and made again: her provider and key come
    // back from her sealed file.
    assert_eq!(reg.evict_idle(), ["alice", "bob"]);
    let alice = reg.lease("alice").unwrap();
    assert_eq!(
        alice.workspace().agent_settings.active_provider_id(),
        "anthropic"
    );
    assert_eq!(
        agent_settings::has_api_key_for(alice.workspace(), "anthropic").await,
        Ok(true)
    );
    assert_eq!(
        agent_settings::has_api_key(alice.workspace()).await,
        Ok(true)
    );

    let file = std::fs::read_to_string(
        dir.path()
            .join("u")
            .join("alice")
            .join("cfg")
            .join(SECRETS_FILE),
    )
    .unwrap();
    assert!(!file.contains(KEY), "{file}");
    assert!(!dir
        .path()
        .join("u")
        .join("bob")
        .join("cfg")
        .join(SECRETS_FILE)
        .exists());
}

/// A server restarted with the wrong key file reports the keys unreadable
/// instead of answering "no key", and a save does not replace them.
#[tokio::test]
async fn a_wrong_key_file_is_reported_not_taken_for_no_key() {
    let dir = tempfile::tempdir().unwrap();
    {
        let reg = registry(dir.path(), 1);
        let alice = reg.lease("alice").unwrap();
        agent_settings::save(alice.workspace(), anthropic_with_key())
            .await
            .unwrap();
    }
    let path = dir
        .path()
        .join("u")
        .join("alice")
        .join("cfg")
        .join(SECRETS_FILE);
    let before = std::fs::read(&path).unwrap();

    let reg = registry(dir.path(), 2);
    let alice = reg.lease("alice").unwrap();
    let answer = agent_settings::has_api_key(alice.workspace()).await;
    assert!(answer.is_err(), "{answer:?}");
    let has_for = agent_settings::has_api_key_for(alice.workspace(), "anthropic").await;
    assert!(has_for.is_err(), "{has_for:?}");
    let resave = agent_settings::save(alice.workspace(), anthropic_with_key()).await;
    assert!(resave.is_err(), "{resave:?}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// The hosted version refuses a provider address and Ollama through the
/// core's own save. The store is the backstop: the core writes a typed key
/// before it reaches the address, so refusing `base_url` before the body
/// runs is the web command table's job (#1190).
#[tokio::test]
async fn a_base_url_or_ollama_is_refused_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), 1);
    let alice = reg.lease("alice").unwrap();
    let with_url = SettingsChange {
        base_url: Some("http://169.254.169.254/".into()),
        ..anthropic_with_key()
    };
    let refused = agent_settings::save(alice.workspace(), with_url).await;
    assert!(refused.is_err(), "{refused:?}");
    let ollama = SettingsChange {
        provider: "ollama".into(),
        ..SettingsChange::default()
    };
    let refused = agent_settings::save(alice.workspace(), ollama).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_ne!(
        alice.workspace().agent_settings.active_provider_id(),
        "ollama"
    );
}
