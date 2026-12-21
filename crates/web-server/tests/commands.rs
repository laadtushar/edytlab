//! `POST /api/cmd/{name}` over a fixture project (ADR 0013 §9 row 3).

mod support;

use std::sync::Arc;

use app_core::commands::{history, markers};
use app_core::host::Host;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;
use web_server::policy::NOT_CLEARED;
use web_server::router;

/// The read commands served so far answer over HTTP exactly what their
/// bodies answer the desktop on the same workspace.
#[tokio::test]
async fn read_commands_answer_what_the_desktop_answers() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let (ws, host) = (state.workspace.clone(), Arc::clone(&state.host));
    let host: &dyn Host = &*host;
    let app = router(state);
    let cookie = support::sign_in(&app).await;

    let head = history::get_session_head(&ws, host).expect("head");
    let desktop: [(&str, Value, Value); 4] = [
        ("get_session_head", json!({}), json!(head)),
        (
            "get_node",
            json!({"id": head}),
            serde_json::to_value(history::get_node(&ws, host, head.clone()).expect("node"))
                .expect("json"),
        ),
        (
            "get_graph",
            Value::Null,
            serde_json::to_value(history::get_graph(&ws, host).expect("graph")).expect("json"),
        ),
        (
            "list_markers",
            json!({}),
            serde_json::to_value(markers::list_markers(&ws, host).expect("markers")).expect("json"),
        ),
    ];
    for (name, args, expected) in desktop {
        let (status, body) = support::invoke(&app, &cookie, name, args).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        assert_eq!(body, expected, "{name}");
    }
}

/// A write through the server lands in the project, and a later read sees it.
#[tokio::test]
async fn a_marker_added_over_http_is_listed() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let cookie = support::sign_in(&app).await;
    let (status, head) = support::invoke(
        &app,
        &cookie,
        "add_marker",
        json!({"time": 1.5, "name": "verse"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{head}");
    assert!(head.is_string(), "{head}");
    let (status, listed) = support::invoke(&app, &cookie, "list_markers", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<_> = listed
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|m| m.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(names, ["verse"]);
}

/// Each kind of failure has its own status, and the body is
/// `{"error": text}`.
#[tokio::test]
async fn failures_answer_their_status_and_text() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let cookie = support::sign_in(&app).await;

    let (status, body) = support::invoke(&app, &cookie, "no_such_command", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"error": "unknown command: no_such_command"}));

    let (status, body) = support::invoke(&app, &cookie, "send_message", json!({})).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(body, json!({"error": NOT_CLEARED}));

    let (status, body) =
        support::invoke(&app, &cookie, "add_marker", json!({"time": "soon"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("invalid arguments")),
        "{body}"
    );

    let (status, body) = support::invoke(&app, &cookie, "get_node", json!({"id": "not-hex"})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(body["error"].is_string(), "{body}");
}

/// With no project open, a command fails with the desktop's own text.
#[tokio::test]
async fn a_command_with_no_project_answers_the_desktop_text() {
    let mut state = web_server::AppState::new(app_core::state::Workspace::new(), support::OWNER);
    state.dev_login = true;
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    let (status, body) = support::invoke(&app, &cookie, "get_session_head", Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body,
        json!({"error": app_core::error::CommandError::NoSession.to_string()})
    );
}

/// Someone signed in who does not own the workspace is refused.
#[tokio::test]
async fn another_user_is_refused() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let token = state.sessions.start("eve");
    let app = router(state);
    let (status, body) = support::invoke(
        &app,
        &format!("{}={token}", web_server::auth::COOKIE),
        "get_session_head",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "this workspace is not yours"}));
}

/// Arguments come as JSON only; a form post from another site is refused.
#[tokio::test]
async fn arguments_that_are_not_json_are_refused() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let cookie = support::sign_in(&app).await;
    let res = app
        .oneshot(
            Request::post("/api/cmd/add_marker")
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("time=1&name=x"))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

/// A change sent from another origin is refused once the server knows its own.
#[tokio::test]
async fn a_change_from_another_origin_is_refused() {
    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.origin = Some("https://edytlab.example".into());
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    let res = app
        .oneshot(
            Request::post("/api/cmd/add_marker")
                .header(header::COOKIE, cookie)
                .header(header::ORIGIN, "https://evil.example")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"time":1,"name":"x"}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_health_check_needs_no_session() {
    let dir = support::project();
    let res = router(support::state_with(dir.path()))
        .oneshot(
            Request::get("/healthz")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}
