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
    let lease = state.registry.lease(support::OWNER).expect("lease");
    let (ws, host) = (lease.workspace().clone(), Arc::clone(lease.host()));
    drop(lease);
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

    let (status, body) = support::invoke(&app, &cookie, "download_ml_model", json!({})).await;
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
    // A malformed id is the caller's mistake (#1362).
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].is_string(), "{body}");
}

/// With no project open, a command fails with the desktop's own text.
#[tokio::test]
async fn a_command_with_no_project_answers_the_desktop_text() {
    let state = support::state(web_server::registry::Limits::default());
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    let (status, body) = support::invoke(&app, &cookie, "get_session_head", Value::Null).await;
    // 409, not a fault (#1360); the text is what the window reads.
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"error": app_core::error::CommandError::NoSession.to_string()})
    );
}

/// Two users at once (§7): each gets their own workspace, so another user
/// never reads the owner's project, and a cancel by one does not stop the
/// other's tool.
#[tokio::test]
async fn two_users_get_separate_workspaces() {
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        max_workspaces_per_process: 2,
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let (dana, eve) = (
        support::cookie_for(&state, support::OWNER),
        support::cookie_for(&state, "eve"),
    );
    let registry = Arc::clone(&state.registry);
    let app = router(state);

    let (status, _) = support::invoke(&app, &dana, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = support::invoke(&app, &eve, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "eve has no project open");
    assert_eq!(
        body,
        json!({"error": app_core::error::CommandError::NoSession.to_string()})
    );
    assert_eq!(registry.users(), [support::OWNER, "eve"]);

    let (status, _) = support::invoke(&app, &eve, "cancel_long_running_tool", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let progress = |user: &str| {
        let lease = registry.lease(user).expect("lease");
        lease.workspace().progress.cancelled()
    };
    assert!(progress("eve"));
    assert!(
        !progress(support::OWNER),
        "eve's cancel does not reach dana"
    );
}

/// Over the storage quota a command that writes is refused with 507 and one
/// that reads still runs.
#[tokio::test]
async fn over_the_quota_writes_are_refused_and_reads_run() {
    let root = tempfile::tempdir().expect("tempdir");
    let data = web_server::registry::DataRoot::new(root.path());
    let project = data.user_dir(support::OWNER).join("p").join("one");
    std::fs::create_dir_all(&project).expect("mkdir");
    let fixture = support::project();
    copy_dir(fixture.path(), &project);
    let limits = web_server::registry::Limits {
        quota_bytes: Some(1),
        ..Default::default()
    };
    let mut state = web_server::AppState::new(Arc::new(web_server::WorkspaceRegistry::new(
        limits,
        Some(data),
    )));
    state.dev_user = Some(support::OWNER.into());
    support::open(&state, support::OWNER, &project);
    let app = router(state);
    let cookie = support::sign_in(&app).await;

    let (status, body) = support::invoke(
        &app,
        &cookie,
        "add_marker",
        json!({"time": 1.0, "name": "x"}),
    )
    .await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(body, json!({"error": web_server::quota::OVER_QUOTA}));
    let (status, _) = support::invoke(&app, &cookie, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK);
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    for entry in std::fs::read_dir(from).expect("read_dir").flatten() {
        let dest = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            std::fs::create_dir_all(&dest).expect("mkdir");
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).expect("copy");
        }
    }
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

/// Past the user's request rate the server answers 429 with `Retry-After`,
/// and only for that user.
#[tokio::test]
async fn past_the_rate_a_request_is_answered_429() {
    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.limits = Arc::new(web_server::limits::RateLimits::new(2, 60));
    let eve = support::cookie_for(&state, "eve");
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    for _ in 0..2 {
        let (status, _) = support::invoke(&app, &dana, "get_session_head", json!({})).await;
        assert_eq!(status, StatusCode::OK);
    }
    let res = app
        .clone()
        .oneshot(
            Request::post("/api/cmd/get_session_head")
                .header(header::COOKIE, &dana)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        res.headers().get(header::RETRY_AFTER).map(|v| v.as_bytes()),
        Some(&b"1"[..])
    );
    let (status, _) = support::invoke(&app, &eve, "list_markers", Value::Null).await;
    assert_ne!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "eve has her own bucket"
    );
}

/// A name the server does not serve answers 404 or 501 without using up the
/// rate, so the app's boot, which still asks for such commands, cannot trip it.
#[tokio::test]
async fn unserved_names_do_not_use_up_the_rate() {
    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.limits = Arc::new(web_server::limits::RateLimits::new(1, 0));
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    for _ in 0..5 {
        let (status, _) = support::invoke(&app, &dana, "download_ml_model", json!({})).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        let (status, _) = support::invoke(&app, &dana, "no_such_command", json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (status, _) = support::invoke(&app, &dana, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK, "the one token is still there");
    let (status, _) = support::invoke(&app, &dana, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// Two users chatting at once (§7): Plan first, the selection the agent
/// sees and a cancel set by one user stay in that user's workspace, and an
/// answer to one user's plan card does not reach the other's.
#[tokio::test]
async fn two_users_keep_their_own_chat_state() {
    let (dana_dir, eve_dir) = (support::project(), support::project());
    let state = support::state(web_server::registry::Limits {
        max_workspaces_per_process: 2,
        ..Default::default()
    });
    support::open(&state, support::OWNER, dana_dir.path());
    support::open(&state, "eve", eve_dir.path());
    let (dana, eve) = (
        support::cookie_for(&state, support::OWNER),
        support::cookie_for(&state, "eve"),
    );
    let registry = Arc::clone(&state.registry);
    let app = router(state);

    let plan_first = |cookie: String| {
        let app = app.clone();
        async move {
            let (status, body) = support::invoke(&app, &cookie, "get_plan_first", json!({})).await;
            assert_eq!(status, StatusCode::OK);
            body
        }
    };
    let before = plan_first(dana.clone()).await;
    let (status, body) =
        support::invoke(&app, &eve, "set_plan_first", json!({"enabled": true})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(plan_first(eve.clone()).await, json!(true));
    assert_eq!(
        plan_first(dana.clone()).await,
        before,
        "eve's choice is hers"
    );

    let (status, body) = support::invoke(
        &app,
        &eve,
        "set_selection_context",
        json!({"range": {"start_sec": 1.0, "end_sec": 2.5}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let selection = |user: &str| {
        registry
            .lease(user)
            .expect("lease")
            .workspace()
            .selection_snapshot()
    };
    assert_eq!(
        selection("eve"),
        Some(tools::Range {
            start_sec: 1.0,
            end_sec: 2.5
        })
    );
    assert_eq!(
        selection(support::OWNER),
        None,
        "dana's agent sees no range"
    );

    let (status, _) = support::invoke(&app, &eve, "cancel_long_running_tool", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let cancelled = |user: &str| {
        registry
            .lease(user)
            .expect("lease")
            .workspace()
            .progress
            .cancelled()
    };
    assert!(cancelled("eve"));
    assert!(
        !cancelled(support::OWNER),
        "eve's cancel does not reach dana"
    );

    // With no turn waiting, an answer to the plan card is a no-op for both,
    // and neither user's answer is left for the other's next turn.
    for (cookie, name) in [(&eve, "reject_plan"), (&dana, "approve_plan")] {
        let (status, body) = support::invoke(&app, cookie, name, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
    }
}

/// A second turn while one runs is refused with 409 (§7).
#[tokio::test]
async fn a_second_turn_is_answered_409() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let running = state
        .limits
        .admit(
            support::OWNER,
            web_server::limits::Ask::Exclusive(web_server::limits::Exclusive::Turn),
        )
        .expect("the first turn");
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    let (status, body) =
        support::invoke(&app, &cookie, "send_message", json!({"text": "again"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"error": web_server::limits::Exclusive::Turn.busy_text()})
    );
    drop(running);
}

/// A damaged project is a fault, not the caller's mistake (#1362, from the
/// security review's probe): with the head's node file gone, reads answer
/// 500, while a node id the caller made up answers 404.
#[tokio::test]
async fn a_damaged_store_is_a_fault_and_an_unknown_id_is_not_found() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let cookie = support::sign_in(&app).await;
    let (status, head) = support::invoke(&app, &cookie, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{head}");

    let unknown = "11".repeat(32);
    for (cmd, args) in [
        ("get_node", json!({"id": unknown})),
        ("set_head_to", json!({"nodeId": unknown})),
        ("rename_node", json!({"nodeId": unknown, "label": "x"})),
        ("get_render_warnings", json!({"node": unknown})),
    ] {
        let (status, body) = support::invoke(&app, &cookie, cmd, args).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{cmd}: {body}");
    }

    let hex = head.as_str().expect("head id").to_owned();
    let file = dir
        .path()
        .join(".audiograph")
        .join("nodes")
        .join(&hex[0..2])
        .join(format!("{hex}.json"));
    std::fs::remove_file(&file).expect("the head's node file");
    // (`get_graph` and `get_project_meta` answer without the head's node.)
    for cmd in ["list_tracks", "list_markers"] {
        let (status, body) = support::invoke(&app, &cookie, cmd, json!({})).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{cmd}: {body}");
    }
}
