//! The built web app: `GET /` and `GET /assets/{*file}` (#1192).
//!
//! The browser build (`VITE_EDYTLAB_TRANSPORT=http vite build`) is one
//! `index.html` and an `assets/` folder whose file names carry a content hash
//! (Vite's default `build.assetsDir`, <https://vite.dev/config/build-options>).
//! So:
//!
//! - `index.html` is sent `Cache-Control: no-cache` and no validator, so a
//!   browser fetches it whole on every load and a deploy reaches every tab
//!   on its next one. Each copy carries a fresh style nonce (#1341): a
//!   `<meta name="csp-nonce">` the app hands to WaveSurfer, and the same
//!   nonce in that response's `style-src` ([`crate::security::Headers::page_csp`]).
//!   A 304 would pair a stored page's old nonce with a new policy, so the page
//!   has no `ETag` or `Last-Modified`.
//! - a file under `assets/` is sent `public, max-age=31536000, immutable`
//!   (MDN, <https://developer.mozilla.org/docs/Web/HTTP/Headers/Cache-Control#immutable>):
//!   its name changes whenever its bytes do, so it never needs asking again.
//!
//! Assets are read with tower-http's `ServeFile`/`ServeDir`, which give the
//! content type from the extension, ranges, `ETag`/`Last-Modified` and 304s,
//! and refuse a path with a `..` (or any segment that is not a plain name).
//! Directories are never listed or completed with `index.html`.
//!
//! Nothing else falls through to the page: there is no catch-all route, so an
//! unknown path, `/api/...` included, is a 404 and never `index.html`. The app
//! has no client-side routes (the sign-in link returns to `/`), so it needs
//! none. With no `--web-root` both routes answer 404.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use tower::ServiceExt;
use tower_http::services::ServeDir;

use crate::AppState;

/// `Cache-Control` on `index.html`: keep it, but revalidate on every load.
pub const INDEX_CACHE: &str = "no-cache";

/// `Cache-Control` on a hashed file under `assets/`.
pub const ASSET_CACHE: &str = "public, max-age=31536000, immutable";

/// The `<meta>` that carries a page's style nonce, read by the app's
/// `lib/styleNonce.ts`.
pub const NONCE_META: &str = "csp-nonce";

/// `GET /`: the app's `index.html`, with a style nonce of its own.
pub async fn index(State(state): State<AppState>) -> Response {
    let Some(root) = state.web_root.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(html) = tokio::fs::read_to_string(root.join("index.html")).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(nonce) = style_nonce() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Some(page) = with_nonce(&html, &nonce) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "index.html has no <head>",
        )
            .into_response();
    };
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("text/html")),
            (header::CACHE_CONTROL, HeaderValue::from_static(INDEX_CACHE)),
            (
                header::CONTENT_SECURITY_POLICY,
                state.security.page_csp(&nonce),
            ),
        ],
        page,
    )
        .into_response()
}

/// 128 random bits from the OS, base64: a nonce for one load of the page.
/// `None` only if the OS has no randomness to give.
fn style_nonce() -> Option<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// `html` with the nonce's `<meta>` first in its `<head>`; `None` if it has
/// no `<head>` (not a build of the app).
fn with_nonce(html: &str, nonce: &str) -> Option<String> {
    let at = html.find("<head>")? + "<head>".len();
    let meta = format!("<meta name=\"{NONCE_META}\" content=\"{nonce}\">");
    Some(format!("{}{meta}{}", &html[..at], &html[at..]))
}

/// `GET /assets/{*file}`: one hashed file of the build.
pub async fn asset(State(state): State<AppState>, req: Request) -> Response {
    let Some(root) = state.web_root.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // ServeDir resolves the request's own path, so strip the route's prefix
    // from the raw (still percent-encoded) path rather than rebuild it from
    // the decoded capture: decoding twice would turn `%252e` into `.`.
    let (mut parts, body) = req.into_parts();
    let Some(rest) = parts.uri.path().strip_prefix("/assets") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(uri) = rest.parse::<Uri>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    parts.uri = uri;
    let res = ServeDir::new(root.join("assets"))
        .append_index_html_on_directories(false)
        .oneshot(Request::from_parts(parts, body))
        .await
        .map(IntoResponse::into_response)
        .unwrap_or_else(|never| match never {});
    with_cache(res, ASSET_CACHE)
}

/// `res` with `Cache-Control: cache` if it carries the file (200, 206) or
/// confirms the cached copy (304). A 404 or 416 is left uncached, so a file
/// that appears later is not hidden behind a stored miss.
fn with_cache(mut res: Response<Body>, cache: &'static str) -> Response<Body> {
    let status = res.status();
    if status.is_success() || status == StatusCode::NOT_MODIFIED {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    }
    res
}
