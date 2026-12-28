//! `GET /` and `GET /assets/{*file}` serve the browser build (#1192): the
//! right content types, `index.html` fetched whole on every load with a style
//! nonce of its own (#1341), hashed assets
//! cached for a year, no path out of the build, and no unknown path (an
//! `/api/...` one included) answered with the page.

mod support;

use std::path::Path;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;
use web_server::router;
use web_server::web::{ASSET_CACHE, INDEX_CACHE};

const INDEX: &str = "<!doctype html><html><head><title>edytlab</title><script type=\"module\" src=\"/assets/index-AbC123.js\"></script></head></html>";

/// A build like Vite's (`index.html` and hashed files in `assets/`) inside
/// a folder that also holds a file the server must never send.
fn build() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("secret.txt"), "outside the build").unwrap();
    let web = dir.path().join("web");
    let assets = web.join("assets");
    std::fs::create_dir_all(assets.join("sub")).unwrap();
    std::fs::write(web.join("index.html"), INDEX).unwrap();
    std::fs::write(assets.join("index-AbC123.js"), "export {};").unwrap();
    std::fs::write(assets.join("index-AbC123.css"), "body{}").unwrap();
    std::fs::write(assets.join("geist-latin-Xy9.woff2"), [0u8, 1, 2, 3]).unwrap();
    std::fs::write(assets.join("logo-Q1w.svg"), "<svg/>").unwrap();
    std::fs::write(assets.join("sub").join("index.html"), "a directory's page").unwrap();
    dir
}

fn app(build: &Path, web_root: Option<&Path>) -> Router {
    let mut state = support::state_with(build);
    state.web_root = web_root.map(Path::to_path_buf);
    router(state)
}

async fn get(app: &Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    get_with(app, Request::get(uri).body(Body::empty()).unwrap()).await
}

async fn get_with(app: &Router, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, String) {
    let res = app.clone().oneshot(req).await.expect("response");
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn the_page_is_served_signed_out_with_a_fresh_style_nonce_on_every_load() {
    let dir = build();
    let project = support::project();
    let app = app(project.path(), Some(&dir.path().join("web")));
    let (status, headers, body) = get(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/html");
    assert_eq!(headers[header::CACHE_CONTROL], INDEX_CACHE);
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    // No validator: a 304 would pair a stored page's nonce with a new policy.
    assert!(!headers.contains_key(header::ETAG));
    assert!(!headers.contains_key(header::LAST_MODIFIED));

    // The page is the build's, with the nonce's <meta> first in <head>.
    let nonce = nonce_of(&body);
    assert_eq!(
        body,
        INDEX.replace(
            "<head>",
            &format!("<head><meta name=\"csp-nonce\" content=\"{nonce}\">")
        )
    );
    // The same nonce, and only it, admits inline styles.
    let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    let style = csp
        .split("; ")
        .find(|d| d.starts_with("style-src "))
        .expect("style-src");
    assert_eq!(style, format!("style-src 'self' 'nonce-{nonce}'"));

    // Every load gets its own.
    let (_, again, body) = get(&app, "/").await;
    let second = nonce_of(&body);
    assert_ne!(second, nonce);
    assert!(again[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .contains(&format!("'nonce-{second}'")));
}

/// The nonce in a page's `<meta name="csp-nonce">`: 128 bits as base64.
fn nonce_of(page: &str) -> String {
    let start = page.find("content=\"").expect("the nonce's meta") + "content=\"".len();
    let nonce = &page[start..start + page[start..].find('"').unwrap()];
    assert_eq!(nonce.len(), 24, "{nonce}");
    assert!(nonce
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)));
    nonce.to_owned()
}

#[tokio::test]
async fn hashed_assets_carry_their_type_and_are_cached_for_a_year() {
    let dir = build();
    let project = support::project();
    let app = app(project.path(), Some(&dir.path().join("web")));
    for (path, kind) in [
        ("/assets/index-AbC123.js", "text/javascript"),
        ("/assets/index-AbC123.css", "text/css"),
        ("/assets/geist-latin-Xy9.woff2", "font/woff2"),
        ("/assets/logo-Q1w.svg", "image/svg+xml"),
    ] {
        let (status, headers, _) = get(&app, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(headers[header::CONTENT_TYPE], kind, "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], ASSET_CACHE, "{path}");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
    }
    // A missing asset is a plain 404, not cached, so a later deploy shows it.
    let (status, headers, _) = get(&app, "/assets/index-Old999.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!headers.contains_key(header::CACHE_CONTROL));
}

#[tokio::test]
async fn no_spelling_of_an_asset_path_leaves_the_build() {
    let dir = build();
    let project = support::project();
    let app = app(project.path(), Some(&dir.path().join("web")));
    for uri in [
        "/assets/../index.html",
        "/assets/../../secret.txt",
        "/assets/%2e%2e/%2e%2e/secret.txt",
        "/assets/..%2f..%2fsecret.txt",
        "/assets/%2e%2e%2f%2e%2e%2fsecret.txt",
        "/assets/%252e%252e/%252e%252e/secret.txt",
        "/assets/sub/../../../secret.txt",
        "/assets/..%5c..%5csecret.txt",
        "/assets//secret.txt",
        "/assets/%00",
        // A directory is never listed or completed with its index.html.
        "/assets/",
        "/assets/sub",
        "/assets/sub/",
    ] {
        let (status, _, body) = get(&app, uri).await;
        assert!(
            status.is_client_error(),
            "{uri} answered {status} with {body:?}"
        );
        assert!(!body.contains("outside the build"), "{uri}");
        assert!(!body.contains("a directory's page"), "{uri}");
        assert!(!body.contains("<!doctype html>"), "{uri}");
    }
}

#[tokio::test]
async fn an_unknown_path_is_a_404_and_never_the_page() {
    let dir = build();
    let project = support::project();
    let app = app(project.path(), Some(&dir.path().join("web")));
    for uri in [
        "/api/nope",
        "/api/cmd",
        "/api/",
        "/index.html",
        "/sign-in",
        "/secret.txt",
        "/web/index.html",
    ] {
        let (status, _, body) = get(&app, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert!(!body.contains("<!doctype html>"), "{uri} answered the page");
    }
    // A command route is still the command route, not the page.
    let res = app
        .clone()
        .oneshot(
            Request::post("/api/cmd/list_markers")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn with_no_web_root_both_routes_are_404() {
    let project = support::project();
    let app = app(project.path(), None);
    for uri in ["/", "/assets/index-AbC123.js"] {
        let (status, ..) = get(&app, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
}
