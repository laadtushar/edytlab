//! Saving and testing a provider key on the web (#1185, ADR 0013 §8): two
//! users signed in at once each keep their own key, and no answer, refusal or
//! sealed file repeats one. Only a provider at its own address is taken: an
//! address in the request, Ollama (the server's own machine) and the ChatGPT
//! plan are refused before anything is stored or sent.

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine;
use serde_json::json;
use web_server::registry::{DataRoot, Limits};
use web_server::secrets::{MasterKeys, Secrets, SecretsBackend, SECRETS_FILE};
use web_server::{router, AppState, WorkspaceRegistry};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ALICE_KEY: &str = "edytlab-alice-web-key-0123456789";
const BOB_KEY: &str = "edytlab-bob-web-key-9876543210";

fn state(root: &Path) -> AppState {
    let line = format!(
        "k1 {}",
        base64::engine::general_purpose::STANDARD.encode([9u8; 32])
    );
    let keys = MasterKeys::parse(Path::new("keys"), &line).unwrap();
    let limits = Limits {
        idle_ttl: Duration::ZERO,
        max_workspaces_per_process: 4,
        quota_bytes: None,
        ..Limits::default()
    };
    let registry = WorkspaceRegistry::new(limits, Some(DataRoot::new(root)))
        .with_secrets(Arc::new(Secrets::new(SecretsBackend::Sealed(keys))));
    AppState::new(Arc::new(registry))
}

/// Every file under `dir`, read whole.
fn every_file(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(every_file(&path));
        } else {
            out.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    out
}

#[tokio::test]
async fn two_users_save_their_own_keys_and_no_answer_repeats_one() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let alice = support::cookie_for(&state, "alice");
    let bob = support::cookie_for(&state, "bob");
    let app = router(state);

    let (status, body) = support::invoke(
        &app,
        &alice,
        "save_provider_settings",
        json!({"provider": "anthropic", "key": ALICE_KEY}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(ALICE_KEY), "{body}");
    let (status, body) = support::invoke(
        &app,
        &bob,
        "save_provider_settings",
        json!({"provider": "openai", "key": BOB_KEY, "baseUrl": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for (cookie, provider, expected) in [
        (&alice, "anthropic", true),
        (&alice, "openai", false),
        (&bob, "openai", true),
        (&bob, "anthropic", false),
    ] {
        let (status, body) = support::invoke(
            &app,
            cookie,
            "has_api_key_for",
            json!({"provider": provider}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!(expected), "{provider}");
    }
    let (_, active) = support::invoke(&app, &bob, "get_active_provider", json!({})).await;
    assert_eq!(active, json!("openai"));
    let (_, active) = support::invoke(&app, &alice, "get_active_provider", json!({})).await;
    assert_eq!(active, json!("anthropic"));

    // On disk, each key only sealed, in its own user's folder.
    for (path, bytes) in every_file(dir.path()) {
        for key in [ALICE_KEY, BOB_KEY] {
            assert!(
                !bytes.windows(key.len()).any(|w| w == key.as_bytes()),
                "{} holds a key in the clear",
                path.display()
            );
        }
    }
    assert!(dir.path().join("u/alice/cfg").join(SECRETS_FILE).is_file());
    assert!(dir.path().join("u/bob/cfg").join(SECRETS_FILE).is_file());
}

#[tokio::test]
async fn an_address_ollama_and_the_plan_are_refused_and_nothing_is_sent() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let alice = support::cookie_for(&state, "alice");
    let app = router(state);

    let refused = [
        (
            "save_provider_settings",
            json!({"provider": "openai", "key": ALICE_KEY, "baseUrl": server.uri()}),
        ),
        (
            "save_provider_settings",
            json!({"provider": "ollama", "key": ""}),
        ),
        ("save_provider_settings", json!({"provider": "chatgpt"})),
        (
            "test_api_key_for",
            json!({"provider": "openai", "key": ALICE_KEY, "baseUrl": server.uri()}),
        ),
        (
            "test_api_key_for",
            json!({"provider": "ollama", "key": ALICE_KEY}),
        ),
        (
            "test_api_key_for",
            json!({"provider": "chatgpt", "key": ALICE_KEY}),
        ),
    ];
    for (name, args) in refused {
        let (status, body) = support::invoke(&app, &alice, name, args.clone()).await;
        // A command that ran and refused answers 500, as every refusal does (§2).
        assert!(!status.is_success(), "{name} {args}: {status} {body}");
        let text = body.to_string();
        assert!(text.contains("not offered"), "{name} {args}: {text}");
        assert!(!text.contains(ALICE_KEY), "{name} echoed the key: {text}");
    }
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "a refused request reached the address it named"
    );
    let (_, has) = support::invoke(
        &app,
        &alice,
        "has_api_key_for",
        json!({"provider": "openai"}),
    )
    .await;
    assert_eq!(has, json!(false), "a refused save stored the key");

    // The picker offers only what a save takes.
    let (_, listed) = support::invoke(&app, &alice, "list_providers", json!({})).await;
    assert_eq!(
        listed,
        json!(["anthropic", "openrouter", "openai", "groq", "gemini"])
    );
}

/// The order every new person meets: the key is saved in the first-run
/// settings, before any project is open, so no agent can be built then.
/// Opening a project must build it, as the desktop's open does; before,
/// every message on the web answered "no agent configured".
#[tokio::test]
async fn a_key_saved_before_a_project_opens_gives_the_project_an_agent() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let alice = support::cookie_for(&state, "alice");
    let registry = Arc::clone(&state.registry);
    let app = router(state);

    let (status, body) = support::invoke(
        &app,
        &alice,
        "save_provider_settings",
        json!({"provider": "anthropic", "key": ALICE_KEY}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let has_agent = || async {
        let lease = registry.existing("alice").expect("alice's workspace");
        let agent = lease.workspace().agent.lock().await;
        agent.is_some()
    };
    assert!(!has_agent().await, "no project is open yet");

    let (status, body) =
        support::invoke(&app, &alice, "create_project", json!({"name": "Song"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["path"].as_str().expect("an id").to_owned();
    let (status, body) = support::invoke(&app, &alice, "open_project", json!({"path": id})).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Built at once when nothing holds the agent's slot, else just after.
    let mut built = false;
    for _ in 0..50 {
        if has_agent().await {
            built = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(built, "opening the project built no agent");

    // Save As moves the workspace to the copy; the agent is built again so
    // it edits the copy, not the project left behind (#506 on the web).
    let rebuilds = registry
        .existing("alice")
        .expect("alice's workspace")
        .workspace()
        .agent_settings
        .rebuilds();
    let (status, body) =
        support::invoke(&app, &alice, "create_project", json!({"name": "Copy"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let copy = body["path"].as_str().expect("an id").to_owned();
    let (status, body) =
        support::invoke(&app, &alice, "save_project_as", json!({"dest": copy})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut rebuilt = false;
    for _ in 0..50 {
        let now = registry
            .existing("alice")
            .unwrap()
            .workspace()
            .agent_settings
            .rebuilds();
        if now > rebuilds {
            rebuilt = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(rebuilt, "Save As left the agent on the old project");
}
