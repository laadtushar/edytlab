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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

    /// How many sessions are live now, for the operator's counts (#1358).
    pub fn count(&self) -> usize {
        self.lock().len()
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
    tools::counters::bump("sign_ins", "dev");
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

/// How often refused sign-ins are summarised in the log, at most.
pub const REFUSED_SUMMARY_EVERY: Duration = Duration::from_secs(60);

/// The most distinct addresses one summary counts; past it the line says
/// "at least". Bounds the memory a flood from many addresses can take.
pub const REFUSED_MAX_ADDRESSES: usize = 4096;

/// Refused sign-ins, logged as one summary line per [`REFUSED_SUMMARY_EVERY`]
/// at most, instead of a line each (#1366). The log is capped and shared
/// with every other line, so one line per bad token would let a burst push
/// the warnings that matter out of it. The line counts by reason and counts
/// distinct addresses, but names none.
pub struct RefusedSignIns {
    every: Duration,
    window: Mutex<RefusedWindow>,
}

#[derive(Default)]
struct RefusedWindow {
    /// When the first refusal of this window came; `None` while it is empty.
    started: Option<Instant>,
    count: u64,
    by_reason: BTreeMap<&'static str, u64>,
    /// Up to [`REFUSED_MAX_ADDRESSES`] distinct client keys.
    addresses: HashSet<String>,
    /// More distinct addresses came than the set holds.
    addresses_overflowed: bool,
}

impl Default for RefusedSignIns {
    fn default() -> Self {
        Self::new(REFUSED_SUMMARY_EVERY)
    }
}

impl RefusedSignIns {
    /// Summaries at most once per `every` (shorter in tests).
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            window: Mutex::new(RefusedWindow::default()),
        }
    }

    /// Counts one refusal from `client`. Returns the summary of the window
    /// before it when that window is `every` old, to log; this refusal then
    /// starts the next window.
    pub fn record(&self, client: &str, reason: &'static str, now: Instant) -> Option<String> {
        let mut window = self.window.lock().unwrap_or_else(|e| e.into_inner());
        let summary = Self::take_if_due(&mut window, self.every, now);
        window.started.get_or_insert(now);
        window.count += 1;
        *window.by_reason.entry(reason).or_default() += 1;
        if !window.addresses.contains(client) {
            if window.addresses.len() < REFUSED_MAX_ADDRESSES {
                window.addresses.insert(client.to_owned());
            } else {
                window.addresses_overflowed = true;
            }
        }
        summary
    }

    /// The summary of the current window once it is `every` old, to log;
    /// `None` while it is younger or empty. Called on a timer, so a burst
    /// is reported even if no refusal follows it.
    pub fn take_due(&self, now: Instant) -> Option<String> {
        let mut window = self.window.lock().unwrap_or_else(|e| e.into_inner());
        Self::take_if_due(&mut window, self.every, now)
    }

    fn take_if_due(window: &mut RefusedWindow, every: Duration, now: Instant) -> Option<String> {
        let started = window.started?;
        let age = now.saturating_duration_since(started);
        if age < every {
            return None;
        }
        let w = std::mem::take(window);
        let reasons = w
            .by_reason
            .iter()
            .map(|(reason, n)| format!("{reason} {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let addresses = if w.addresses_overflowed {
            format!("at least {}", w.addresses.len())
        } else {
            w.addresses.len().to_string()
        };
        Some(format!(
            "{} refused sign-in(s) from {addresses} address(es) in the last {} s ({reasons})",
            w.count,
            age.as_secs()
        ))
    }

    /// Logs [`Self::take_due`]'s summary every `period` until `this` is dropped.
    pub fn spawn_logger(this: &Arc<Self>, period: Duration) -> tokio::task::JoinHandle<()> {
        let weak: Weak<Self> = Arc::downgrade(this);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(period);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(refused) = weak.upgrade() else {
                    return;
                };
                if let Some(line) = refused.take_due(Instant::now()) {
                    tracing::info!("{line}");
                }
            }
        })
    }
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
    if state
        .sign_in_limits
        .admit(&client, crate::limits::Ask::Light)
        .is_err()
    {
        tools::counters::refused("sign_in_rate");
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
            tools::counters::refused("sign_in_keys_unavailable");
            return error_body(
                StatusCode::SERVICE_UNAVAILABLE,
                "sign-in is unavailable; try again shortly",
            )
            .into_response();
        }
        Err(refused) => {
            // Summarised, not a line each (#1366).
            if let Some(line) =
                state
                    .refused_sign_ins
                    .record(&client, refused.reason(), Instant::now())
            {
                tracing::info!("{line}");
            }
            tools::counters::refused("sign_in_token");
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
    tools::counters::bump("sign_ins", "supabase");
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
    fn refused_sign_ins_give_one_line_per_window_with_the_counts() {
        let refused = RefusedSignIns::new(Duration::from_secs(60));
        let t0 = Instant::now();
        assert_eq!(
            refused.take_due(t0),
            None,
            "nothing refused, nothing logged"
        );
        let mut lines = Vec::new();
        // Ten minutes of refusals, ten a second from three addresses.
        for i in 0..6000u64 {
            let at = t0 + Duration::from_millis(i * 100);
            let reason = if i % 2 == 0 { "malformed" } else { "expired" };
            lines.extend(refused.record(&format!("a{}", i % 3), reason, at));
        }
        lines.extend(refused.take_due(t0 + Duration::from_secs(700)));
        assert_eq!(lines.len(), 10, "one line a minute: {lines:?}");
        assert!(
            lines[0].starts_with("600 refused sign-in(s) from 3 address(es) in the last 60 s"),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].ends_with("(expired 300, malformed 300)"),
            "{}",
            lines[0]
        );
        let total: u64 = lines
            .iter()
            .map(|l| l.split(' ').next().unwrap().parse::<u64>().unwrap())
            .sum();
        assert_eq!(total, 6000, "every refusal counted once");
        assert_eq!(refused.take_due(t0 + Duration::from_secs(900)), None);
    }

    #[test]
    fn a_refused_summary_waits_for_its_minute() {
        let refused = RefusedSignIns::new(Duration::from_secs(60));
        let t0 = Instant::now();
        assert_eq!(refused.record("a", "malformed", t0), None);
        assert_eq!(refused.take_due(t0 + Duration::from_secs(59)), None);
        let line = refused.take_due(t0 + Duration::from_secs(60)).unwrap();
        assert!(
            line.starts_with("1 refused sign-in(s) from 1 address(es)"),
            "{line}"
        );
    }

    #[test]
    fn refused_sign_ins_hold_a_bounded_number_of_addresses() {
        let refused = RefusedSignIns::new(Duration::from_secs(60));
        let t0 = Instant::now();
        for i in 0..(REFUSED_MAX_ADDRESSES + 500) {
            refused.record(&format!("10.0.{}.{}", i / 256, i % 256), "malformed", t0);
        }
        assert_eq!(
            refused.window.lock().unwrap().addresses.len(),
            REFUSED_MAX_ADDRESSES
        );
        let line = refused.take_due(t0 + Duration::from_secs(60)).unwrap();
        assert!(
            line.starts_with(&format!(
                "{} refused sign-in(s) from at least {REFUSED_MAX_ADDRESSES} address(es)",
                REFUSED_MAX_ADDRESSES + 500
            )),
            "{line}"
        );
        assert!(
            refused.window.lock().unwrap().addresses.is_empty(),
            "freed after the line"
        );
    }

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
