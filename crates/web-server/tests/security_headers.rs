//! Every response carries the security headers (ADR 0013 §7, #1192): a
//! refusal by the sign-in layer, a public route and a signed-in command.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use tower::ServiceExt;
use web_server::security::{Headers, HSTS};
use web_server::{router, AppState};

fn assert_headers(res: &axum::response::Response, csp: &str) {
    let h = res.headers();
    assert_eq!(h[header::CONTENT_SECURITY_POLICY], csp);
    assert_eq!(h[header::STRICT_TRANSPORT_SECURITY], HSTS);
    assert_eq!(h["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn every_response_carries_the_security_headers() {
    let dir = support::project();
    let state = support::state_with(dir.path());
    let csp = state.security.csp().to_string();
    let app = router(state);
    let cookie = support::sign_in(&app).await;

    let refused = app
        .clone()
        .oneshot(
            Request::post("/api/cmd/list_markers")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_headers(&refused, &csp);

    let public = app
        .clone()
        .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(public.status(), StatusCode::NO_CONTENT);
    assert_headers(&public, &csp);

    let served = app
        .oneshot(
            Request::post("/api/cmd/get_session_head")
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(served.status(), StatusCode::OK);
    assert_headers(&served, &csp);
}

#[tokio::test]
async fn the_session_cookie_meets_the_host_prefix_rules() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let res = app
        .oneshot(
            Request::post("/auth/dev-login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let set = res.headers()[header::SET_COOKIE].to_str().unwrap();
    let attrs: Vec<&str> = set.split("; ").collect();
    assert!(attrs[0].starts_with("__Host-"), "{set}");
    assert!(
        attrs.contains(&"Secure") && attrs.contains(&"Path=/"),
        "{set}"
    );
    assert!(!set.to_ascii_lowercase().contains("domain="), "{set}");
}

#[test]
fn the_policy_is_the_shipped_one_without_the_desktop_sources() {
    let csp = Headers::new(&["https://abc.supabase.co".into()]).unwrap();
    let csp = csp.csp();
    for gone in [
        "asset:",
        "asset.localhost",
        "ipc:",
        "ipc.localhost",
        "127.0.0.1",
    ] {
        assert!(!csp.contains(gone), "{gone} in {csp}");
    }
    let directives: Vec<&str> = csp.split("; ").collect();
    assert!(directives.contains(&"connect-src 'self' https://abc.supabase.co"));
    assert!(directives.contains(&"frame-ancestors 'none'"));
    assert!(directives.contains(&"script-src 'self'"));
    assert!(directives.contains(&"object-src 'none'"));
    assert!(directives.contains(&"img-src 'self' data: blob:"));
    // Playback streams from /api/file, on the page's own origin.
    assert!(directives.contains(&"media-src 'self' blob:"));
    // Every directive the desktop app ships is kept.
    let conf: serde_json::Value = serde_json::from_str(include_str!(
        "../../../apps/desktop/src-tauri/tauri.conf.json"
    ))
    .unwrap();
    for name in conf["app"]["security"]["csp"].as_object().unwrap().keys() {
        assert!(
            directives.iter().any(|d| d.split(' ').next() == Some(name)),
            "{name} missing from {csp}"
        );
    }
}

#[test]
fn without_extra_origins_the_page_connects_only_to_this_server() {
    let registry =
        web_server::WorkspaceRegistry::new(web_server::registry::Limits::default(), None);
    let csp = AppState::new(std::sync::Arc::new(registry)).security;
    assert!(csp.csp().split("; ").any(|d| d == "connect-src 'self'"));
}
