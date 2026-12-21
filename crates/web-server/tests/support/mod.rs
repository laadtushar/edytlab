//! A router over a fixture project, and requests against it with
//! `tower::ServiceExt::oneshot`.

#![allow(dead_code)]

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use app_core::state::Workspace;
use web_server::AppState;

pub const OWNER: &str = "dana";

/// A project whose head is one empty ten-second node.
pub fn project() -> tempfile::TempDir {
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

/// A dev-mode state serving `dir`, opened, to [`OWNER`].
pub fn state_with(dir: &std::path::Path) -> AppState {
    let ws = Workspace::new();
    app_core::open_project::open_project_with(&ws, dir.to_path_buf(), |_, _| {}).expect("open");
    let mut state = AppState::new(ws, OWNER);
    state.dev_login = true;
    state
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
