//! Open sign-up's limits (#1194) over HTTP: the account cap and waitlist,
//! the server-wide disk mark and the per-address sign-in limit.

mod support;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use web_server::admission::{Admission, AdmissionSettings, Disk, DiskUsage};
use web_server::registry::{DataRoot, Limits, SystemClock};
use web_server::supabase::Supabase;
use web_server::{router, AppState, WorkspaceRegistry};
use wiremock::MockServer;

/// A volume whose fill the test sets.
#[derive(Default)]
struct FakeDisk(AtomicU64);

impl Disk for FakeDisk {
    fn usage(&self, _: &Path) -> io::Result<DiskUsage> {
        Ok(DiskUsage {
            total: 100,
            available: 100 - self.0.load(Ordering::SeqCst),
        })
    }
}

/// A state over a data root with `max_accounts` and the given disk.
fn state(root: &Path, max_accounts: usize, disk: Arc<FakeDisk>) -> AppState {
    let data = DataRoot::new(root);
    let settings = AdmissionSettings {
        max_accounts,
        disk_high_water: 85,
    };
    let admission = Admission::load_with(data.clone(), settings, disk, Arc::new(SystemClock))
        .expect("admission");
    let limits = Limits {
        max_workspaces_per_process: 4,
        ..Limits::default()
    };
    let registry = WorkspaceRegistry::new(limits, Some(data)).with_admission(Arc::new(admission));
    AppState::new(Arc::new(registry))
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.expect("response");
    let status = res.status();
    let bytes = res.into_body().collect().await.expect("body").to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON")
    };
    (status, body)
}

async fn account(app: &Router, cookie: &str) -> (StatusCode, Value) {
    let req = Request::get("/api/account")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("request");
    send(app, req).await
}

#[tokio::test]
async fn past_the_cap_a_new_user_waits_and_every_command_is_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path(), 1, Arc::default());
    let ann = support::cookie_for(&state, "ann");
    let bob = support::cookie_for(&state, "bob");
    let app = router(state);

    assert_eq!(
        account(&app, &ann).await,
        (StatusCode::OK, json!({"status": "active"}))
    );
    assert_eq!(
        account(&app, &bob).await,
        (
            StatusCode::OK,
            json!({"status": "waitlisted", "position": 1})
        )
    );
    for name in [
        "get_session_head",
        "add_marker",
        "list_recent_projects",
        "workspace_status",
    ] {
        let (status, body) = support::invoke(&app, &bob, name, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}: {body}");
    }
    assert!(!DataRoot::new(root.path()).user_dir("bob").exists());
    let (status, _) = support::invoke(&app, &ann, "get_session_head", json!({})).await;
    assert_ne!(status, StatusCode::FORBIDDEN, "ann has an account");
}

#[tokio::test]
async fn past_the_disk_mark_writes_stop_for_everyone_and_reads_go_on() {
    let root = tempfile::tempdir().expect("tempdir");
    let project = support::project();
    // dana's account is older than the full disk, which is measured once
    // for ten seconds, so it is full from the start here.
    std::fs::create_dir_all(DataRoot::new(root.path()).user_dir(support::OWNER)).expect("mkdir");
    let disk = Arc::new(FakeDisk(AtomicU64::new(90)));
    let state = state(root.path(), 10, disk);
    support::open(&state, support::OWNER, project.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let eve = support::cookie_for(&state, "eve");
    let app = router(state);
    let (status, body) =
        support::invoke(&app, &dana, "add_marker", json!({"time": 1.0, "name": "x"})).await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{body}");
    let (status, _) = support::invoke(&app, &dana, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK, "reads still work");
    assert_eq!(
        account(&app, &eve).await,
        (
            StatusCode::OK,
            json!({"status": "waitlisted", "position": 1})
        ),
        "no new account past the mark"
    );
    let upload = Request::put("/api/uploads/take.wav")
        .header(header::COOKIE, dana.as_str())
        .header(header::CONTENT_LENGTH, "4")
        .body(Body::from("RIFF"))
        .expect("request");
    let (status, body) = send(&app, upload).await;
    assert_eq!(
        status,
        StatusCode::INSUFFICIENT_STORAGE,
        "uploads stop too: {body}"
    );
    for (name, args) in [
        ("create_project", json!({"name": "new"})),
        ("save_project_as", json!({"dest": "copy"})),
    ] {
        let (status, body) = support::invoke(&app, &dana, name, args).await;
        assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{name}: {body}");
    }
}

fn hosted(root: &Path, server: &MockServer) -> AppState {
    let mut state = state(root, 10, Arc::default());
    state.supabase = Some(Arc::new(
        Supabase::new(&server.uri()).expect("loopback project"),
    ));
    state
}

#[tokio::test]
async fn sign_in_is_limited_per_client_address() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = MockServer::start().await;
    let mut state = hosted(root.path(), &server);
    state.sign_in_limits = Arc::new(web_server::limits::RateLimits::new(2, 1));
    state.proxy_hops = 1;
    let app = router(state);
    let attempt = |ip: &'static str| {
        Request::post("/auth/session")
            .header("x-forwarded-for", ip)
            .header(header::AUTHORIZATION, "Bearer not-a-token")
            .body(Body::empty())
            .expect("request")
    };
    for _ in 0..2 {
        assert_eq!(
            send(&app, attempt("203.0.113.7")).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    let res = app
        .clone()
        .oneshot(attempt("203.0.113.7"))
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers().contains_key(header::RETRY_AFTER));
    assert_eq!(
        send(&app, attempt("198.51.100.1")).await.0,
        StatusCode::UNAUTHORIZED,
        "another address has its own allowance"
    );
}
