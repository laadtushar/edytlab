//! ADR 0013 §2: every route not listed as public answers 401 without a
//! session, so a route cannot be added without sign-in by forgetting it.
//! Owner-approved guard (decision card, 2026-12-21).

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use tower::ServiceExt;
use web_server::router;
use web_server::routes::{method, ROUTES};

/// The route's path with each `{param}` filled in.
fn concrete(path: &str) -> String {
    path.split('/')
        .map(|seg| if seg.starts_with('{') { "x" } else { seg })
        .collect::<Vec<_>>()
        .join("/")
}

#[tokio::test]
async fn every_private_route_refuses_a_request_with_no_session() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let private: Vec<_> = ROUTES.iter().filter(|r| !r.public).collect();
    assert!(!private.is_empty());
    for route in private {
        for cookie in [None, Some("edytlab_session=not-a-session")] {
            let mut req = Request::builder()
                .method(method(route))
                .uri(concrete(route.path))
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(cookie) = cookie {
                req = req.header(header::COOKIE, cookie);
            }
            let res = app
                .clone()
                .oneshot(req.body(Body::from("{}")).expect("request"))
                .await
                .expect("response");
            assert_eq!(
                res.status(),
                StatusCode::UNAUTHORIZED,
                "{} {} with cookie {cookie:?}",
                route.method,
                route.path
            );
        }
    }
}

/// The public list is exactly what a signed-out browser needs: the health
/// check, sign-in, and the web app's page and hashed files (#1192, added
/// with the owner's approval).
#[test]
fn only_the_health_check_sign_in_and_the_page_are_public() {
    let public: Vec<_> = ROUTES
        .iter()
        .filter(|r| r.public)
        .map(|r| (r.method, r.path))
        .collect();
    // `/auth/session` (Supabase sign-in) added with the owner's OK
    // (decision card, 2026-12-21).
    assert_eq!(
        public,
        [
            ("GET", "/healthz"),
            ("POST", "/auth/dev-login"),
            ("GET", "/"),
            ("GET", "/assets/{*file}"),
            ("POST", "/auth/session"),
        ]
    );
}

/// Without `--dev-user` the dev sign-in route does not sign anyone in.
#[tokio::test]
async fn the_dev_sign_in_is_off_unless_dev_mode_is_on() {
    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.dev_user = None;
    let res = router(state)
        .oneshot(
            Request::post("/auth/dev-login")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert!(res.headers().get(header::SET_COOKIE).is_none());
}
