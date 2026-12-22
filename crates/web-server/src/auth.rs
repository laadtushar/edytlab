//! Sign-in on every private route (ADR 0013 §2, "Auth on every route").
//!
//! A session is an opaque random token in an HttpOnly, Secure, SameSite=Lax
//! cookie, mapped to a user here. Two routes start one:
//!
//! - `POST /auth/session` (Supabase Auth, open question 5): the browser
//!   sends its Supabase access token as `Authorization: Bearer`, the server
//!   verifies it ([`crate::supabase`]) and the session lasts as long as the
//!   token. The browser posts each refreshed token again, which replaces the
//!   session; `POST /api/sign-out` ends it.
//! - `POST /auth/dev-login`: signs anyone in as the dev user, offered only
//!   with `--dev-user` on a loopback address.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use std::net::SocketAddr;

use axum::extract::ConnectInfo;

use crate::admission::client_key;
use crate::cmd::error_body;
use crate::limits::TOO_MANY;
use crate::supabase::Refused;
use crate::AppState;

/// The session cookie's name. The `__Host-` prefix makes a browser refuse
/// the cookie unless it is `Secure`, has `Path=/` and names no `Domain`, so
/// a sibling subdomain cannot set or shadow it
/// (<https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Set-Cookie#cookie_prefixes>).
pub const COOKIE: &str = "__Host-edytlab_session";

/// The signed-in user, put on a request by [`require_user`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User(pub String);

#[derive(Clone)]
struct Session {
    user: String,
    /// Unix seconds; `None` for a dev session, which lasts the process.
    expires_at: Option<u64>,
    /// When the user last clicked a sign-in link, Unix seconds, if known.
    signed_in_at: Option<u64>,
}

/// Session token to user.
#[derive(Clone, Default)]
pub struct Sessions(Arc<Mutex<HashMap<String, Session>>>);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Sessions {
    /// Starts a session for `user` that lasts the process, and returns its
    /// token.
    pub fn start(&self, user: &str) -> String {
        self.insert(user, None, None)
    }

    /// Starts a session for `user` that ends at `expires_at` (Unix seconds),
    /// and returns its token. Sessions already over are dropped.
    pub fn start_until(&self, user: &str, expires_at: u64) -> String {
        self.start_verified(user, expires_at, None)
    }

    /// [`Self::start_until`], remembering when the user last signed in by
    /// email link (see [`Self::signed_in_at`]).
    pub fn start_verified(&self, user: &str, expires_at: u64, signed_in_at: Option<u64>) -> String {
        let now = unix_now();
        self.lock()
            .retain(|_, s| s.expires_at.is_none_or(|at| at > now));
        self.insert(user, Some(expires_at), signed_in_at)
    }

    fn insert(&self, user: &str, expires_at: Option<u64>, signed_in_at: Option<u64>) -> String {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let session = Session {
            user: user.to_owned(),
            expires_at,
            signed_in_at,
        };
        self.lock().insert(token.clone(), session);
        token
    }

    /// The user a live token belongs to.
    pub fn user(&self, token: &str) -> Option<String> {
        let mut sessions = self.lock();
        let session = sessions.get(token)?;
        if session.expires_at.is_some_and(|at| at <= unix_now()) {
            sessions.remove(token);
            return None;
        }
        Some(session.user.clone())
    }

    /// When the user of session `token` last signed in by email link, Unix
    /// seconds; `None` for a dev session or when the token did not say.
    pub fn signed_in_at(&self, token: &str) -> Option<u64> {
        self.lock().get(token)?.signed_in_at
    }

    /// Ends the session `token`, if there is one.
    pub fn end(&self, token: &str) {
        self.lock().remove(token);
    }

    /// Ends every session of `user`, in every browser: their account is
    /// gone.
    pub fn end_user(&self, user: &str) {
        self.lock().retain(|_, s| s.user != user);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The value of the session cookie, if the request sends one.
pub(crate) fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value)
}

/// Refuses a request with no live session (401), and one that changes
/// something from another origin (403); otherwise puts the [`User`] on it.
pub async fn require_user(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let Some(user) = session_token(req.headers()).and_then(|t| state.sessions.user(t)) else {
        return error_body(StatusCode::UNAUTHORIZED, "sign in first").into_response();
    };
    if !same_origin(&state, req.method(), req.headers()) {
        return error_body(StatusCode::FORBIDDEN, "cross-origin request refused").into_response();
    }
    req.extensions_mut().insert(User(user));
    next.run(req).await
}

/// A request that changes something must not come from another site: when
/// the server knows its own origin and the browser sends an `Origin`, they
/// must match. `GET` and `HEAD` change nothing.
fn same_origin(state: &AppState, method: &Method, headers: &HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD) {
        return true;
    }
    match (&state.origin, headers.get(header::ORIGIN)) {
        (Some(ours), Some(theirs)) => theirs.as_bytes() == ours.as_bytes(),
        _ => true,
    }
}

/// The `Set-Cookie` for session `token`, kept by the browser for `max_age`
/// seconds when given (0 deletes it), or for the browser's session.
pub(crate) fn session_cookie(token: &str, max_age: Option<u64>) -> Response {
    let mut cookie = format!("{COOKIE}={token}; HttpOnly; Secure; SameSite=Lax; Path=/");
    if let Some(age) = max_age {
        cookie.push_str(&format!("; Max-Age={age}"));
    }
    match HeaderValue::from_str(&cookie) {
        Ok(value) => (StatusCode::NO_CONTENT, [(header::SET_COOKIE, value)]).into_response(),
        Err(_) => error_body(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not set the session",
        )
        .into_response(),
    }
}

/// `POST /auth/dev-login`: signs the caller in as the dev user. Answers 404
/// unless the server was started with `--dev-user`.
pub async fn dev_login(State(state): State<AppState>) -> Response {
    let Some(user) = &state.dev_user else {
        return error_body(StatusCode::NOT_FOUND, "no such route").into_response();
    };
    session_cookie(&state.sessions.start(user), None)
}

/// The token of an `Authorization: Bearer <token>` header.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

/// `POST /auth/session`: trades a Supabase access token, sent as
/// `Authorization: Bearer`, for a session that ends when the token does.
/// A session the request already carries is ended, so a refreshed token
/// replaces it. 401 for a token that does not verify, 503 when Supabase's
/// keys cannot be fetched, 404 when the server has no Supabase project.
pub async fn supabase_session(State(state): State<AppState>, req: Request) -> Response {
    let Some(supabase) = &state.supabase else {
        return error_body(StatusCode::NOT_FOUND, "no such route").into_response();
    };
    // Limited per client address before any work, so a flood of tokens
    // costs a map lookup (#1194).
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    let client = client_key(req.headers(), peer, state.proxy_hops);
    if state.sign_in_limits.admit(&client, "sign_in").is_err() {
        let wait = state.sign_in_limits.retry_after(&client).as_secs().max(1);
        let mut res = error_body(StatusCode::TOO_MANY_REQUESTS, TOO_MANY).into_response();
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(wait));
        return res;
    }
    // A sign-in from another site would sign the browser in as someone else.
    if !same_origin(&state, req.method(), req.headers()) {
        return error_body(StatusCode::FORBIDDEN, "cross-origin request refused").into_response();
    }
    let Some(token) = bearer(req.headers()) else {
        return error_body(
            StatusCode::UNAUTHORIZED,
            "send the access token as a Bearer token",
        )
        .into_response();
    };
    let verified = match supabase.verify(token).await {
        Ok(verified) => verified,
        Err(refused @ Refused::KeysUnavailable(_)) => {
            tracing::warn!("sign-in: {refused}");
            return error_body(
                StatusCode::SERVICE_UNAVAILABLE,
                "sign-in is unavailable; try again shortly",
            )
            .into_response();
        }
        Err(refused) => {
            tracing::info!("sign-in refused: {refused}");
            return error_body(StatusCode::UNAUTHORIZED, "the sign-in was not accepted")
                .into_response();
        }
    };
    // A token issued before the account was deleted still verifies until
    // it expires; it must not sign in to an empty new account.
    if state.registry.admission().is_deleted(&verified.user) {
        return error_body(StatusCode::FORBIDDEN, "this account was deleted").into_response();
    }
    if let Some(old) = session_token(req.headers()) {
        state.sessions.end(old);
    }
    let session =
        state
            .sessions
            .start_verified(&verified.user, verified.expires_at, verified.signed_in_at);
    session_cookie(
        &session,
        Some(verified.expires_at.saturating_sub(unix_now())),
    )
}

/// `POST /api/sign-out`: ends the request's session and deletes its cookie.
/// Behind [`require_user`], so it needs a live session.
pub async fn sign_out(State(state): State<AppState>, req: Request) -> Response {
    if let Some(token) = session_token(req.headers()) {
        state.sessions.end(token);
    }
    session_cookie("", Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_ends_at_its_expiry_and_on_sign_out() {
        let sessions = Sessions::default();
        let past = sessions.start_until("u1", unix_now() - 1);
        assert_eq!(sessions.user(&past), None);
        let live = sessions.start_until("u2", unix_now() + 600);
        assert_eq!(sessions.user(&live).as_deref(), Some("u2"));
        sessions.end(&live);
        assert_eq!(sessions.user(&live), None);
        let dev = sessions.start("dana");
        assert_eq!(sessions.user(&dev).as_deref(), Some("dana"));
    }

    #[test]
    fn end_user_ends_every_session_of_that_user_only() {
        let sessions = Sessions::default();
        let a = sessions.start_verified("u1", unix_now() + 600, Some(5));
        let b = sessions.start("u1");
        let other = sessions.start("u2");
        assert_eq!(sessions.signed_in_at(&a), Some(5));
        assert_eq!(sessions.signed_in_at(&b), None);
        sessions.end_user("u1");
        assert_eq!(sessions.user(&a), None);
        assert_eq!(sessions.user(&b), None);
        assert_eq!(sessions.user(&other).as_deref(), Some("u2"));
    }

    #[test]
    fn the_bearer_token_is_read_from_authorization() {
        let mut headers = HeaderMap::new();
        assert_eq!(bearer(&headers), None);
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc"),
        );
        assert_eq!(bearer(&headers), Some("abc"));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bearer  abc "),
        );
        assert_eq!(bearer(&headers), Some("abc"));
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert_eq!(bearer(&headers), None);
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer "));
        assert_eq!(bearer(&headers), None);
    }

    #[test]
    fn the_session_cookie_is_found_among_others() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; __Host-edytlab_session=abc; b=2"),
        );
        assert_eq!(session_token(&headers), Some("abc"));
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("__Host-edytlab_sessionx=abc"),
        );
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    fn a_change_from_another_origin_is_refused_and_a_read_is_not() {
        let registry = crate::WorkspaceRegistry::new(crate::registry::Limits::default(), None);
        let mut state = AppState::new(std::sync::Arc::new(registry));
        state.origin = Some("https://edytlab.example".into());
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!same_origin(&state, &Method::POST, &headers));
        assert!(same_origin(&state, &Method::GET, &headers));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://edytlab.example"),
        );
        assert!(same_origin(&state, &Method::POST, &headers));
    }
}
