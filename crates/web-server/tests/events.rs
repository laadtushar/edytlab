//! `GET /api/events` (ADR 0013 §9 row 4): a command's events reach the
//! stream as the desktop's host sees them, a reconnect replays what it
//! missed, and a browser whose missed events are gone gets a resync.

mod support;

use std::sync::Arc;
use std::time::Duration;

use app_core::commands::markers;
use app_core::host::test_support::CollectingHost;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use web_server::events::RESYNC;
use web_server::router;

/// One SSE frame as the browser reads it.
#[derive(Debug, Clone, PartialEq)]
struct Frame {
    id: String,
    event: String,
    data: Value,
}

/// Opens the stream with `cookie` (and `last_id`, as `Last-Event-ID`).
async fn open(app: &Router, cookie: &str, last_id: Option<&str>) -> axum::response::Response {
    let mut req = Request::get("/api/events?project=p").header(header::COOKIE, cookie);
    if let Some(id) = last_id {
        req = req.header("last-event-id", id);
    }
    app.clone()
        .oneshot(req.body(Body::empty()).expect("request"))
        .await
        .expect("response")
}

/// Reads frames from an open stream until it has `n`, skipping comment
/// lines; fails after five seconds.
async fn frames(body: &mut Body, n: usize) -> Vec<Frame> {
    let mut text = String::new();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while out.len() < n {
            let chunk = body
                .frame()
                .await
                .expect("the stream ended early")
                .expect("a body frame");
            let Ok(data) = chunk.into_data() else {
                continue;
            };
            text.push_str(std::str::from_utf8(&data).expect("utf-8"));
            while let Some(end) = text.find("\n\n") {
                let block: String = text.drain(..end + 2).collect();
                let mut frame = (String::new(), String::new(), String::new());
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("id: ") {
                        frame.0 = v.to_owned();
                    } else if let Some(v) = line.strip_prefix("event: ") {
                        frame.1 = v.to_owned();
                    } else if let Some(v) = line.strip_prefix("data: ") {
                        frame.2 = v.to_owned();
                    }
                }
                if !frame.1.is_empty() {
                    out.push(Frame {
                        id: frame.0,
                        event: frame.1,
                        data: serde_json::from_str(&frame.2).expect("JSON data"),
                    });
                }
            }
        }
    })
    .await
    .expect("frames within five seconds");
    out
}

/// [`support::OWNER`]'s workspace host.
fn host(state: &web_server::AppState) -> Arc<web_server::ServerHost> {
    let lease = state.registry.lease(support::OWNER).expect("open");
    Arc::clone(lease.host())
}

/// Waits until the server has the stream registered, so an event sent next
/// reaches it live.
async fn until_subscribed(state: &web_server::AppState, n: usize) {
    for _ in 0..200 {
        if host(state).events().subscribers() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the stream never subscribed");
}

/// Adding a marker over HTTP sends the stream what the desktop's host sees
/// for the same command: the same event names and payloads, in order.
#[tokio::test]
async fn a_commands_events_reach_the_stream_as_the_desktop_sees_them() {
    // The desktop path: the command body against a collecting host.
    let desktop_dir = support::project();
    let desktop = app_core::state::Workspace::new();
    app_core::open_project::open_project_with(
        &desktop,
        desktop_dir.path().to_path_buf(),
        |_, _| {},
    )
    .expect("open");
    let collecting = Arc::new(CollectingHost::default());
    markers::add_marker(&desktop, collecting.as_ref(), 1.5, "verse".into()).expect("add");
    markers::add_marker(&desktop, collecting.as_ref(), 3.0, "chorus".into()).expect("add");

    // The server path.
    let dir = support::project();
    let state = support::state_with(dir.path());
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let res = open(&app, &cookie, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE].to_str().unwrap(),
        "text/event-stream"
    );
    let mut body = res.into_body();
    until_subscribed(&state, 1).await;
    for (time, name) in [(1.5, "verse"), (3.0, "chorus")] {
        let (status, _) = support::invoke(
            &app,
            &cookie,
            "add_marker",
            json!({"time": time, "name": name}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    let got = frames(&mut body, 2).await;
    let got: Vec<(String, Value)> = got.into_iter().map(|f| (f.event, f.data)).collect();
    assert_eq!(got, collecting.events());
}

/// A browser that reconnects with the id it last saw gets the events after
/// it before any live one, and none it already had.
#[tokio::test]
async fn a_reconnect_replays_what_it_missed() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;

    let mut first = open(&app, &cookie, None).await.into_body();
    until_subscribed(&state, 1).await;
    support::invoke(
        &app,
        &cookie,
        "add_marker",
        json!({"time": 1.0, "name": "a"}),
    )
    .await;
    let seen = frames(&mut first, 1).await;
    drop(first);

    // Missed while away.
    support::invoke(
        &app,
        &cookie,
        "add_marker",
        json!({"time": 2.0, "name": "b"}),
    )
    .await;
    support::invoke(
        &app,
        &cookie,
        "add_marker",
        json!({"time": 3.0, "name": "c"}),
    )
    .await;

    let mut again = open(&app, &cookie, Some(&seen[0].id)).await.into_body();
    let replayed = frames(&mut again, 2).await;
    assert_eq!(
        replayed
            .iter()
            .map(|f| f.event.as_str())
            .collect::<Vec<_>>(),
        vec![markers::MARKER_CHANGED, markers::MARKER_CHANGED]
    );
    assert_ne!(replayed[0].id, seen[0].id);
    assert_ne!(replayed[0].id, replayed[1].id);
    assert_eq!(replayed[1].id, host(&state).events().latest_id());
}

/// A browser whose last id the ring cannot answer (another process's, so its
/// missed events are gone) gets one resync, carrying the current id.
#[tokio::test]
async fn a_late_browser_gets_a_resync() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    support::invoke(
        &app,
        &cookie,
        "add_marker",
        json!({"time": 1.0, "name": "a"}),
    )
    .await;

    let mut body = open(&app, &cookie, Some("0ldepoch-41")).await.into_body();
    let got = frames(&mut body, 1).await;
    assert_eq!(
        got,
        vec![Frame {
            id: host(&state).events().latest_id(),
            event: RESYNC.to_owned(),
            data: Value::Null,
        }]
    );
}

/// Someone else signed in reaches only their own workspace: with none open,
/// the stream is refused, and never shows the owner's events.
#[tokio::test]
async fn another_user_cannot_listen() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let cookie = support::cookie_for(&state, "eve");
    let app = router(state);
    let res = open(&app, &cookie, None).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
