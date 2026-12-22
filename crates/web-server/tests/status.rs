//! `workspace_status`, the command only the server has (#1189).

mod support;

use serde_json::{json, Value};
use web_server::registry::Limits;
use web_server::routes::router;
use web_server::usage::{Meter, DEFAULT_RENDER_MINUTES, DEFAULT_STEMS_MINUTES};

/// With no workspace it says nothing is open and shows the day's budget;
/// once a project is open it says so.
#[tokio::test]
async fn it_reports_the_workspace_and_the_days_budget() {
    let state = support::state(Limits::default());
    let app = router(state.clone());
    let cookie = support::cookie_for(&state, support::OWNER);

    let (status, body) = support::invoke(&app, &cookie, "workspace_status", Value::Null).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["open"], false);
    assert_eq!(body["turn"], false);
    assert_eq!(body["render"], false);
    assert_eq!(body["planWaiting"], false);
    assert_eq!(body["jobs"], json!([]));
    assert_eq!(body["renderLine"], json!({"waiting": 0}));
    let budget = f64::from(DEFAULT_RENDER_MINUTES) * 60.0;
    assert_eq!(
        body["usage"]["render"],
        json!({"used": 0.0, "left": budget, "budget": budget})
    );
    let stems = f64::from(DEFAULT_STEMS_MINUTES) * 60.0;
    assert_eq!(body["usage"]["stems"]["budget"], stems);
    // No server limits configured in this test process.
    assert_eq!(body["aiAudioLine"], Value::Null);

    let dir = support::project();
    support::open(&state, support::OWNER, dir.path());
    state.usage.record(support::OWNER, Meter::Render, 90.0);
    let (_, body) = support::invoke(&app, &cookie, "workspace_status", json!({})).await;
    assert_eq!(body["open"], true);
    assert_eq!(body["usage"]["render"]["used"], 90.0);
}

/// Asking does not make a workspace, so a page that polls cannot take a
/// slot in a full process or keep an evicted workspace alive.
#[tokio::test]
async fn asking_makes_no_workspace() {
    let state = support::state(Limits::default());
    let app = router(state.clone());
    let cookie = support::cookie_for(&state, "eve");
    let (status, _) = support::invoke(&app, &cookie, "workspace_status", json!({})).await;
    assert_eq!(status, 200);
    assert!(state.registry.users().is_empty());
}

/// It needs a session like every other command.
#[tokio::test]
async fn it_needs_a_session() {
    let state = support::state(Limits::default());
    let app = router(state);
    let (status, _) = support::invoke(&app, "", "workspace_status", json!({})).await;
    assert_eq!(status, 401);
}
