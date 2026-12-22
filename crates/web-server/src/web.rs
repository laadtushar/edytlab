//! The built web app: `GET /` and `GET /assets/{*file}` (#1192).
//!
//! The browser build (`VITE_EDYTLAB_TRANSPORT=http vite build`) is one
//! `index.html` and an `assets/` folder whose file names carry a content hash
//! (Vite's default `build.assetsDir`, <https://vite.dev/config/build-options>).
//! So:
//!
//! - `index.html` is sent `Cache-Control: no-cache`: a browser keeps it but
//!   asks again each time (a 304 when unchanged), so a deploy reaches every
//!   tab on its next load.
//! - a file under `assets/` is sent `public, max-age=31536000, immutable`
//!   (MDN, <https://developer.mozilla.org/docs/Web/HTTP/Headers/Cache-Control#immutable>):
//!   its name changes whenever its bytes do, so it never needs asking again.
//!
//! Files are read with tower-http's `ServeFile`/`ServeDir`, which give the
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
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

use crate::AppState;

/// `Cache-Control` on `index.html`: keep it, but revalidate on every load.
pub const INDEX_CACHE: &str = "no-cache";

/// `Cache-Control` on a hashed file under `assets/`.
pub const ASSET_CACHE: &str = "public, max-age=31536000, immutable";

/// `GET /`: the app's `index.html`.
pub async fn index(State(state): State<AppState>, req: Request) -> Response {
    let Some(root) = state.web_root.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let res = ServeFile::new(root.join("index.html"))
        .oneshot(req)
        .await
        .map(IntoResponse::into_response)
        .unwrap_or_else(|never| match never {});
    with_cache(res, INDEX_CACHE)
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
