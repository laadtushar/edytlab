//! A router over a fixture project, and requests against it with
//! `tower::ServiceExt::oneshot`.

#![allow(dead_code)]

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use std::sync::Arc;

use web_server::registry::Limits;
use web_server::{AppState, WorkspaceRegistry};

pub const OWNER: &str = "dana";

/// In the `confined_reads` test binary, confine reads as the real server
/// does (`session::relocate::confine_reads`, which the server's start-up
/// turns on with its limits), before the first project is made or opened.
/// That binary runs the handler tests again through this module; a test
/// binary has no other hook that runs before its tests, so the binary is
/// told apart by its name. Elsewhere this does nothing.
pub fn confine_reads_if_asked() {
    let asked = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_name().map(|n| n.to_string_lossy().into_owned()))
        .is_some_and(|name| name.starts_with("confined_reads"));
    if asked {
        session::relocate::confine_reads();
    }
}

/// A project whose head is one empty ten-second node.
pub fn project() -> tempfile::TempDir {
    confine_reads_if_asked();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = session::Store::open(dir.path()).expect("store");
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
                length_samples: 480_000,
                annotations: Vec::new(),
                sync_lock: false,
            },
            op: None,
        })
        .expect("append");
    dir
}

/// A dev-mode state signing in as [`OWNER`] over a registry with `limits`
/// and no data root.
pub fn state(limits: Limits) -> AppState {
    confine_reads_if_asked();
    let mut state = AppState::new(Arc::new(WorkspaceRegistry::new(limits, None)));
    state.dev_user = Some(OWNER.into());
    state
}

/// Opens `dir` as `user`'s workspace in `state`.
pub fn open(state: &AppState, user: &str, dir: &std::path::Path) {
    let lease = state
        .registry
        .open(user, dir, |ws| {
            app_core::open_project::open_project_with(ws, dir.to_path_buf(), |_, _| {}).map(drop)
        })
        .expect("room")
        .expect("open");
    drop(lease);
}

/// A dev-mode state with `dir` open as [`OWNER`]'s workspace.
pub fn state_with(dir: &std::path::Path) -> AppState {
    let state = state(Limits::default());
    open(&state, OWNER, dir);
    state
}

/// A session cookie for `user`, without the dev route.
pub fn cookie_for(state: &AppState, user: &str) -> String {
    format!(
        "{}={}",
        web_server::auth::COOKIE,
        state.sessions.start(user)
    )
}

/// Signs in through the dev route and returns the cookie to send.
pub async fn sign_in(app: &Router) -> String {
    let res = app
        .clone()
        .oneshot(
            Request::post("/auth/dev-login")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let set = res
        .headers()
        .get(header::SET_COOKIE)
        .expect("a session cookie")
        .to_str()
        .expect("ascii");
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Lax"),
        "{set}"
    );
    set.split(';').next().expect("name=value").to_owned()
}

/// `POST /api/cmd/{name}` with `args` as JSON and `cookie`; the status and
/// the JSON body (`null` for an empty one).
pub async fn invoke(app: &Router, cookie: &str, name: &str, args: Value) -> (StatusCode, Value) {
    let res = app
        .clone()
        .oneshot(
            Request::post(format!("/api/cmd/{name}"))
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(args.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = res.status();
    let bytes = res.into_body().collect().await.expect("body").to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("a JSON body")
    };
    (status, body)
}

/// `seconds` of 8 kHz mono as a WAV file's bytes.
pub fn wav_bytes(seconds: usize) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    let samples: Vec<f32> = (0..8_000 * seconds)
        .map(|i| (i as f32 * 0.01).sin() * 0.5)
        .collect();
    audio_engine::write_wav(&samples, 8_000, 1, &path).unwrap();
    std::fs::read(path).unwrap()
}

/// PUTs `bytes` as upload `name`; answers the status and the body, with
/// any `Retry-After` in front as `retry-after N: `.
pub async fn upload(
    app: &axum::Router,
    cookie: &str,
    name: &str,
    bytes: Vec<u8>,
) -> (StatusCode, String) {
    let res = app
        .clone()
        .oneshot(
            Request::put(format!("/api/uploads/{name}"))
                .header(header::COOKIE, cookie)
                .body(Body::from(bytes))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let retry = res
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body).into_owned();
    (
        status,
        retry.map_or(text.clone(), |r| format!("retry-after {r}: {text}")),
    )
}

/// A fixture project, a router over it with its own uploads folder, and a
/// signed-in cookie.
pub async fn upload_app() -> (tempfile::TempDir, axum::Router, String) {
    let dir = project();
    let mut state = state_with(dir.path());
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = web_server::router(state);
    let cookie = sign_in(&app).await;
    (dir, app, cookie)
}

/// A one-second silent mono 8 kHz WAV.
pub fn write_wav(path: &std::path::Path) {
    confine_reads_if_asked();
    let data: u32 = 16_000;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [8_000u32, 16_000] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [2u16, 16] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(44 + data as usize, 0);
    std::fs::write(path, b).unwrap();
}
