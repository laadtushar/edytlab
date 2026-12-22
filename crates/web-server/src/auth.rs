//! Sign-in on every private route (ADR 0013 §2, "Auth on every route").
//!
//! A session is an opaque random token in an HttpOnly, Secure, SameSite=Lax
//! cookie, mapped to a user here. Supabase Auth (open question 5) will issue
//! sessions after a real sign-in (§9 row 10); until then the only way in is
//! the dev sign-in, which the binary offers only with `--dev-user` on a
//! loopback address.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::cmd::error_body;
use crate::AppState;

/// The session cookie's name. The `__Host-` prefix makes a browser refuse
/// the cookie unless it is `Secure`, has `Path=/` and names no `Domain`, so
/// a sibling subdomain cannot set or shadow it
/// (<https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Set-Cookie#cookie_prefixes>).
pub const COOKIE: &str = "__Host-edytlab_session";

/// The signed-in user, put on a request by [`require_user`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User(pub String);

/// Session token to user.
#[derive(Clone, Default)]
pub struct Sessions(Arc<Mutex<HashMap<String, String>>>);

impl Sessions {
    /// Starts a session for `user` and returns its token.
    pub fn start(&self, user: &str) -> String {
        let token = uuid::Uuid::new_v4().simple().to_string();
        self.lock().insert(token.clone(), user.to_owned());
        token
    }

    /// The user a token belongs to.
    pub fn user(&self, token: &str) -> Option<String> {
        self.lock().get(token).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The value of the session cookie, if the request sends one.
fn session_token(headers: &HeaderMap) -> Option<&str> {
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

/// `POST /auth/dev-login`: signs the caller in as the dev user. Answers 404
/// unless the server was started with `--dev-user`.
pub async fn dev_login(State(state): State<AppState>) -> Response {
    let Some(user) = &state.dev_user else {
        return error_body(StatusCode::NOT_FOUND, "no such route").into_response();
    };
    let token = state.sessions.start(user);
    let cookie = format!("{COOKIE}={token}; HttpOnly; Secure; SameSite=Lax; Path=/");
    match HeaderValue::from_str(&cookie) {
        Ok(value) => (StatusCode::NO_CONTENT, [(header::SET_COOKIE, value)]).into_response(),
        Err(_) => error_body(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not set the session",
        )
        .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
