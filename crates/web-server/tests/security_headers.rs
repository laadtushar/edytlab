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
    // Inline styles come only by the page's nonce (#1341, `web::index`).
    assert!(directives.contains(&"style-src 'self'"));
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

/// The bot-check page (Cloudflare Turnstile) is framed from its own origin,
/// never the app's: `--frame-src` adds exactly that origin, and nothing else
/// in the policy moves.
#[test]
fn a_frame_origin_becomes_frame_src_and_nothing_else_changes() {
    let plain = Headers::new(&["https://abc.supabase.co".into()]).unwrap();
    let framed = Headers::with_frames(
        &["https://abc.supabase.co".into()],
        &["https://check.edytlab.example".into()],
        Some("https://edytlab.example"),
    )
    .unwrap();
    let directives: Vec<&str> = framed.csp().split("; ").collect();
    assert!(directives.contains(&"frame-src https://check.edytlab.example"));
    assert!(directives.contains(&"script-src 'self'"));
    assert!(!framed.csp().contains("challenges.cloudflare.com"));
    let without: Vec<&str> = directives
        .iter()
        .copied()
        .filter(|d| !d.starts_with("frame-src "))
        .collect();
    assert_eq!(without.join("; "), plain.csp());
    assert!(!plain.csp().contains("frame-src"));
}

#[test]
fn the_server_may_not_frame_its_own_origin_or_a_non_origin() {
    for own in ["https://edytlab.example", "https://EDYTLAB.example/"] {
        let err =
            Headers::with_frames(&[], &["https://edytlab.example".into()], Some(own)).unwrap_err();
        assert!(err.contains("own origin"), "{err}");
    }
    // The scheme's default port names the same origin.
    for (own, frame) in [
        ("https://edytlab.example", "https://edytlab.example:443"),
        ("https://edytlab.example:443", "https://edytlab.example"),
        ("http://localhost", "http://localhost:80"),
    ] {
        let err = Headers::with_frames(&[], &[frame.into()], Some(own)).unwrap_err();
        assert!(err.contains("own origin"), "{own} / {frame}: {err}");
    }
    // Another port is another origin.
    assert!(Headers::with_frames(
        &[],
        &["https://edytlab.example:8443".into()],
        Some("https://edytlab.example")
    )
    .is_ok());
    for bad in [
        "http://check.edytlab.example",
        "http://localhost.evil.example",
        "http://127.0.0.1.evil.example",
    ] {
        let err = Headers::with_frames(&[], &[bad.into()], None).unwrap_err();
        assert!(err.contains("https"), "{bad}: {err}");
    }
    for local in [
        "http://localhost:8792",
        "http://127.0.0.1:8792",
        "http://localhost",
    ] {
        assert!(
            Headers::with_frames(&[], &[local.into()], None).is_ok(),
            "{local}"
        );
    }
    for bad in [
        "check.edytlab.example",
        "https://check.edytlab.example/x",
        "https://a.co; script-src *",
    ] {
        assert!(
            Headers::with_frames(&[], &[bad.into()], None).is_err(),
            "{bad}"
        );
    }
}

/// A compromised check page is same-site with the app, so the browser sends
/// it the session cookie: the exact-Origin check is what refuses its POSTs.
#[tokio::test]
async fn a_post_from_the_check_origin_is_refused() {
    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.origin = Some("https://edytlab.example".into());
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    for (path, body) in [
        ("/api/cmd/add_marker", r#"{"time":1,"name":"x"}"#),
        ("/api/account/delete", "{}"),
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::post(path)
                    .header(header::COOKIE, &cookie)
                    .header(header::ORIGIN, "https://check.edytlab.example")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
        let body = axum::body::to_bytes(res.into_body(), 1 << 16)
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains("cross-origin request refused"),
            "{path}: refused for another reason"
        );
    }
}

/// The flags together: `--supabase-url`'s origin joins `connect-src` by
/// itself (PR 1300) and `--frame-src` adds the bot-check page, in one policy.
#[test]
fn the_policy_carries_both_the_sign_in_origin_and_the_check_frame() {
    let headers = Headers::for_server(
        &[],
        Some("https://abcd.supabase.co/"),
        &["https://check.edytlab.example".into()],
        Some("https://edytlab.example"),
    )
    .unwrap();
    let directives: Vec<&str> = headers.csp().split("; ").collect();
    assert!(
        directives.contains(&"connect-src 'self' https://abcd.supabase.co"),
        "{}",
        headers.csp()
    );
    assert!(
        directives.contains(&"frame-src https://check.edytlab.example"),
        "{}",
        headers.csp()
    );
    assert!(directives.contains(&"script-src 'self'"));
    let err = Headers::for_server(
        &[],
        Some("https://abcd.supabase.co"),
        &["https://edytlab.example:443".into()],
        Some("https://edytlab.example"),
    )
    .unwrap_err();
    assert!(
        err.starts_with("--frame-src:") && err.contains("own origin"),
        "{err}"
    );
}
