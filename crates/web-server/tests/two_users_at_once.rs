//! Two people signed in at once, in one process (#1186's condition; #1185,
//! #1191): each has their own key, and neither can use or see the other's
//! key, events or files, through the commands or through the agent's tools.
//!
//! Everything is built the way `edytlab-server` builds it: one
//! [`WorkspaceRegistry`] over a data root (`u/<id>/`), sealed key store,
//! confinement from `new_workspace`, both workspaces live together.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use app_core::agent_settings::{self, SettingsChange};
use app_core::host::Host;
use base64::Engine;
use serde_json::{json, Value};
use tools::{ToolContext, ToolResult};
use web_server::registry::{DataRoot, Lease, Limits};
use web_server::secrets::{MasterKeys, Secrets, SecretsBackend, SECRETS_FILE};
use web_server::WorkspaceRegistry;

const ALICE_KEY: &str = "edytlab-alice-test-key-0123456789";
const BOB_KEY: &str = "edytlab-bob-test-key-9876543210";

fn registry(root: &Path) -> WorkspaceRegistry {
    let line = format!(
        "k1 {}",
        base64::engine::general_purpose::STANDARD.encode([7u8; 32])
    );
    let keys = MasterKeys::parse(Path::new("keys"), &line).unwrap();
    let limits = Limits {
        idle_ttl: Duration::ZERO,
        max_workspaces_per_process: 4,
        quota_bytes: None,
        ..Limits::default()
    };
    WorkspaceRegistry::new(limits, Some(DataRoot::new(root)))
        .with_secrets(Arc::new(Secrets::new(SecretsBackend::Sealed(keys))))
}

/// A one-second mono WAV at `path`.
fn tone(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for n in 0..8_000 {
        let s = ((n as f32 * 440.0 * std::f32::consts::TAU / 8_000.0).sin() * 8_000.0) as i16;
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
}

/// `u/<user>/p/proj` with a project in it and a take beside it.
fn project(root: &Path, user: &str) -> PathBuf {
    let dir = root.join("u").join(user).join("p").join("proj");
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = session::Store::open(&dir).unwrap();
    store
        .append(session::SessionNode {
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: Some("start".into()),
            reasoning: None,
            state: session::SessionState {
                tracks: Vec::new(),
                bus_routing: session::BusGraph::default(),
                master_chain: Vec::new(),
                tempo_map: session::TempoMap::default(),
                key_map: None,
                transcript: None,
                sample_rate: 48_000,
                length_samples: 48_000,
                annotations: Vec::new(),
                sync_lock: false,
            },
            op: None,
        })
        .unwrap();
    drop(store);
    tone(&dir.join("take.wav"));
    dir
}

fn open(reg: &WorkspaceRegistry, user: &str, dir: &Path) -> Lease {
    reg.open(user, dir, |ws| {
        app_core::open_project::open_project_with(ws, dir.to_path_buf(), |_, _| {}).map(drop)
    })
    .expect("not refused")
    .expect("opened")
}

/// Runs `tool` as the agent would, on `lease`'s own dispatcher and store.
fn agent_call(lease: &Lease, tool: &str, args: Value) -> ToolResult {
    let ws = lease.workspace();
    let dispatcher = ws.dispatcher.lock().unwrap();
    let live = ws.store.lock().unwrap().clone().expect("a project is open");
    let mut store = live.lock().unwrap();
    let store = &mut *store;
    let mut clipboard = None;
    let mut ctx = ToolContext {
        store,
        user_message: "",
        clipboard: &mut clipboard,
        allowed_tools: None,
    };
    match dispatcher.invoke(tool, args, &mut ctx) {
        Ok(result) => result,
        // The dispatcher's own refusal (a guarded path) counts as a refusal.
        Err(e) => ToolResult::Error(e.to_string()),
    }
}

fn refused(r: ToolResult, what: &str) -> String {
    match r {
        ToolResult::Error(m) => m,
        ToolResult::Ok(v) => panic!("{what}: expected a refusal, got Ok({v})"),
    }
}

fn track_count(lease: &Lease) -> usize {
    let live = lease.workspace().store.lock().unwrap().clone().unwrap();
    let store = live.lock().unwrap();
    store.get(store.head().unwrap()).unwrap().state.tracks.len()
}

struct Two {
    root: tempfile::TempDir,
    reg: WorkspaceRegistry,
    alice: Lease,
    bob: Lease,
}

fn two() -> Two {
    let root = tempfile::tempdir().unwrap();
    let reg = registry(root.path());
    let a = project(root.path(), "alice");
    let b = project(root.path(), "bob");
    let alice = open(&reg, "alice", &a);
    let bob = open(&reg, "bob", &b);
    assert_eq!(reg.users(), ["alice", "bob"], "both live at once");
    Two {
        root,
        reg,
        alice,
        bob,
    }
}

fn with_key(key: &str) -> SettingsChange {
    SettingsChange {
        provider: "anthropic".into(),
        key: Some(key.into()),
        ..SettingsChange::default()
    }
}

/// Each saves a key at the same moment; each agent holds only its own, each
/// file holds only its owner's, and after both are evicted and made again
/// each gets its own back.
#[tokio::test]
async fn each_user_gets_only_their_own_key() {
    let t = two();
    let (a, b) = tokio::join!(
        agent_settings::save(t.alice.workspace(), with_key(ALICE_KEY)),
        agent_settings::save(t.bob.workspace(), with_key(BOB_KEY)),
    );
    assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
    // The key a provider call is built with is the agent settings' key.
    let key_of = |l: &Lease| l.workspace().agent_settings.api_key_snapshot();
    assert_eq!(key_of(&t.alice).as_deref(), Some(ALICE_KEY));
    assert_eq!(key_of(&t.bob).as_deref(), Some(BOB_KEY));

    for (user, other) in [("alice", BOB_KEY), ("bob", ALICE_KEY)] {
        let file = t
            .root
            .path()
            .join("u")
            .join(user)
            .join("cfg")
            .join(SECRETS_FILE);
        let bytes = std::fs::read_to_string(&file).unwrap();
        assert!(
            !bytes.contains(ALICE_KEY) && !bytes.contains(BOB_KEY),
            "{user}: in clear"
        );
        assert!(!bytes.contains(other));
    }

    let Two {
        root,
        reg,
        alice,
        bob,
    } = t;
    drop((alice, bob));
    assert_eq!(reg.evict_idle(), ["alice", "bob"]);
    let (alice, bob) = (reg.lease("alice").unwrap(), reg.lease("bob").unwrap());
    assert_eq!(key_of(&alice).as_deref(), Some(ALICE_KEY));
    assert_eq!(key_of(&bob).as_deref(), Some(BOB_KEY));
    // One clears hers; the other's stays.
    agent_settings::clear_key(alice.workspace(), "anthropic")
        .await
        .unwrap();
    assert_eq!(
        agent_settings::has_api_key_for(alice.workspace(), "anthropic").await,
        Ok(false)
    );
    assert_eq!(
        agent_settings::has_api_key_for(bob.workspace(), "anthropic").await,
        Ok(true)
    );
    drop(root);
}

/// An event one workspace sends reaches its own subscribers only.
#[tokio::test]
async fn an_event_reaches_only_its_own_user() {
    let t = two();
    let (_, mut to_alice) = t.alice.host().events().subscribe(None);
    let (_, mut to_bob) = t.bob.host().events().subscribe(None);
    t.alice
        .host()
        .emit("job://progress", json!({ "who": "alice" }));
    let got = tokio::time::timeout(Duration::from_secs(1), to_alice.recv())
        .await
        .expect("alice hears her own event")
        .unwrap();
    assert!(format!("{got:?}").contains("alice"), "{got:?}");
    assert!(
        tokio::time::timeout(Duration::from_millis(200), to_bob.recv())
            .await
            .is_err(),
        "bob heard alice's event"
    );
    assert!(!Arc::ptr_eq(t.alice.host(), t.bob.host()));
}

/// The agent's tools reach the user's own project only: not the other
/// user's project or uploads, not their own config folder (where the sealed
/// keys live), not a key file outside the data root.
#[test]
fn the_agent_reaches_only_its_own_users_files() {
    let t = two();
    let root = t.root.path();
    let bob_take = root.join("u/bob/p/proj/take.wav");
    tone(&root.join("u/bob/uploads/up.wav"));
    tone(&root.join("u/alice/cfg/look.wav"));
    tone(&root.join("server-keys/keys.wav"));
    let alice_project = root.join("u/alice/p/proj");

    // Allowed: her own take, relative and absolute; and Bob his.
    for path in [
        "take.wav".to_owned(),
        alice_project.join("take.wav").display().to_string(),
    ] {
        match agent_call(&t.alice, "load", json!({ "path": path })) {
            ToolResult::Ok(_) => {}
            ToolResult::Error(e) => panic!("alice's own {path}: {e}"),
        }
    }
    assert!(matches!(
        agent_call(&t.bob, "load", json!({ "path": "take.wav" })),
        ToolResult::Ok(_)
    ));
    let before = track_count(&t.alice);

    // Refused: everything that is not hers to read.
    for path in [
        bob_take.display().to_string(),
        "../../../bob/p/proj/take.wav".into(),
        root.join("u/bob/uploads/up.wav").display().to_string(),
        root.join("u/alice/cfg/look.wav").display().to_string(),
        "../../cfg/look.wav".into(),
        root.join("u/alice/cfg")
            .join(SECRETS_FILE)
            .display()
            .to_string(),
        root.join("server-keys/keys.wav").display().to_string(),
    ] {
        refused(
            agent_call(&t.alice, "load", json!({ "path": path })),
            &format!("alice loads {path}"),
        );
    }
    assert_eq!(
        track_count(&t.alice),
        before,
        "a refused load added a track"
    );

    // Writes: a render into Bob's folder or her own config is refused, into
    // her project's exports/ allowed (writes go only there).
    let head = {
        let live = t.alice.workspace().store.lock().unwrap().clone().unwrap();
        let head = live.lock().unwrap().head().unwrap();
        head.to_hex()
    };
    for out in [
        root.join("u/bob/p/proj/planted.wav"),
        root.join("u/alice/cfg/planted.wav"),
        root.join("planted.wav"),
    ] {
        refused(
            agent_call(
                &t.alice,
                "render_final",
                json!({ "node_id": head, "format": "wav", "out_path": out.display().to_string() }),
            ),
            &format!("alice renders to {}", out.display()),
        );
        assert!(!out.exists(), "{} was written", out.display());
    }
    let own = alice_project.join("exports").join("mine.wav");
    match agent_call(
        &t.alice,
        "render_final",
        json!({ "node_id": head, "format": "wav", "out_path": own.display().to_string() }),
    ) {
        ToolResult::Ok(_) => assert!(own.exists()),
        ToolResult::Error(e) => panic!("alice's own render: {e}"),
    }
    // Bob's project is as it was.
    assert!(!root.join("u/bob/p/proj/planted.wav").exists());
}

/// Each workspace counts its audio memory to its own user on the shared
/// budget (#1309), in its tools and in its commands' scope alike.
#[test]
fn each_workspace_counts_its_audio_memory_to_its_own_user() {
    let t = two();
    for (lease, name) in [(&t.alice, "alice"), (&t.bob, "bob")] {
        let ws = lease.workspace();
        let user = ws.dispatcher.lock().unwrap().audio_user().cloned();
        assert_eq!(user.as_deref(), Some(name));
        let in_scope = ws.in_command_scope(tools::audio_budget::current_user);
        assert_eq!(in_scope.as_deref(), Some(name));
    }
    assert!(
        tools::audio_budget::current_user().is_none(),
        "the scope ended"
    );
}

/// What the two workspaces share is nothing a user owns: separate hosts,
/// stores, dispatchers and key stores.
#[test]
fn the_two_workspaces_share_no_state() {
    let t = two();
    let (a, b) = (t.alice.workspace(), t.bob.workspace());
    assert!(!Arc::ptr_eq(&a.dispatcher, &b.dispatcher));
    assert!(!Arc::ptr_eq(&a.store, &b.store));
    assert!(!Arc::ptr_eq(&a.agent, &b.agent));
    assert!(!Arc::ptr_eq(
        &a.agent_settings.secret_store(),
        &b.agent_settings.secret_store()
    ));
    assert_ne!(
        a.project_dir.lock().unwrap().clone(),
        b.project_dir.lock().unwrap().clone()
    );
    drop(t.reg);
}
