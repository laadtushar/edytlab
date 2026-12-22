//! edytlab's application core served to browser clients over HTTP (ADR 0013).
//!
//! This is §9 row 3: the router built from one route table ([`routes`]),
//! sign-in on every route that is not listed as public ([`auth`]), and
//! `POST /api/cmd/:name`, which calls a command through
//! [`app_core::registry::call`] and maps its error kinds to HTTP statuses
//! ([`cmd`]). A command that has not answered in [`JOB_AFTER`] is answered
//! `202 {"job": id}` and finishes as a `job://done` event.
//!
//! Row 8 adds tenancy: each signed-in user gets their own workspace from the
//! [`WorkspaceRegistry`], which evicts idle ones and enforces the storage
//! quota ([`quota`]).
//!
//! Row 10 adds sign-in through Supabase Auth: `POST /auth/session` verifies
//! the browser's Supabase access token ([`supabase`]) and starts a session
//! whose user id is the token's `sub`.
//!
//! Not here yet: the event stream (row 4), the file route and uploads
//! (row 5).

use std::sync::Arc;
use std::time::Duration;

/// Sessions, the `require_user` layer and the dev sign-in.
pub mod auth;
/// `POST /api/cmd/{name}`: arguments, statuses and the 5-second job rule.
pub mod cmd;
/// [`host::ServerHost`], the `Host` the commands run against here.
pub mod host;
/// Which commands the web serves (§8); refuses by default.
pub mod policy;
/// The per-user storage quota.
pub mod quota;
/// Live workspaces per user, idle eviction and per-user folders.
pub mod registry;
/// The one route table and the router built from it.
pub mod routes;
/// CSP, HSTS and `nosniff` on every response (§7, #1192).
pub mod security;
/// Supabase Auth access tokens, verified locally.
pub mod supabase;

pub use host::ServerHost;
pub use registry::WorkspaceRegistry;
pub use routes::router;

/// How long a command may run before its request is answered `202` and the
/// result is sent as a `job://done` event instead (§2).
pub const JOB_AFTER: Duration = Duration::from_secs(5);

/// What every request handler shares.
#[derive(Clone)]
pub struct AppState {
    /// Every live workspace; a request finds its user's there.
    pub registry: Arc<WorkspaceRegistry>,
    /// The signed-in sessions.
    pub sessions: auth::Sessions,
    /// The user `POST /auth/dev-login` signs anyone in as, if any. Only the
    /// binary's `--dev-user`, which binds loopback only, sets it.
    pub dev_user: Option<String>,
    /// The Supabase project `POST /auth/session` verifies tokens against;
    /// without one that route answers 404.
    pub supabase: Option<Arc<supabase::Supabase>>,
    /// The origin a request that changes something must come from, when it
    /// sends an `Origin` header (§2).
    pub origin: Option<String>,
    /// [`JOB_AFTER`], shorter in tests.
    pub job_after: Duration,
    /// The security headers every response carries.
    pub security: security::Headers,
}

impl AppState {
    /// A state over `registry`, with no sign-in route, no origin pinned and
    /// the 5 s job rule.
    pub fn new(registry: Arc<WorkspaceRegistry>) -> Self {
        Self {
            registry,
            sessions: auth::Sessions::default(),
            dev_user: None,
            supabase: None,
            origin: None,
            job_after: JOB_AFTER,
            security: security::Headers::default(),
        }
    }
}
