//! edytlab's application core served to browser clients over HTTP (ADR 0013).
//!
//! This is §9 row 3: the router built from one route table ([`routes`]),
//! sign-in on every route that is not listed as public ([`auth`]), and
//! `POST /api/cmd/:name`, which calls a command through
//! [`app_core::registry::call`] and maps its error kinds to HTTP statuses
//! ([`cmd`]). A command that has not answered in [`JOB_AFTER`] is answered
//! `202 {"job": id}` and finishes as a `job://done` event.
//!
//! Row 5 adds [`files`]: `GET /api/file`, `PUT /api/uploads/{name}` and
//! `GET /api/exports/{name}`. Row 8 adds tenancy: each signed-in user gets
//! their own workspace from the [`WorkspaceRegistry`], which evicts idle ones
//! and enforces the storage quota ([`quota`]), and limits each user's request
//! rate and work in flight ([`limits`]).
//!
//! Row 10 adds sign-in through Supabase Auth: `POST /auth/session` verifies
//! the browser's Supabase access token ([`supabase`]) and starts a session
//! whose user id is the token's `sub`.
//!
//! Open sign-up's limits (#1194): new accounts
//! are admitted up to a cap, then wait; writes stop server-wide past a disk
//! high-water mark; sign-in is limited per client address ([`admission`]);
//! `GET /api/account` says where a user stands ([`account`]).
//!
//! Not here yet: the event stream (row 4).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// `GET /api/account`: where the user stands.
pub mod account;
/// The account cap and waitlist, the disk high-water mark.
pub mod admission;
/// Sessions, the `require_user` layer and the dev sign-in.
pub mod auth;
/// `POST /api/cmd/{name}`: arguments, statuses and the 5-second job rule.
pub mod cmd;
/// The file route, uploads and export downloads (ADR 0013 §2, §7).
pub mod files;
/// [`host::ServerHost`], the `Host` the commands run against here.
pub mod host;
/// Per-user rate limits and work in flight.
pub mod limits;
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
    /// Each user's request rate and one-at-a-time work (§7).
    pub limits: Arc<limits::RateLimits>,
    /// The signed-in sessions.
    pub sessions: auth::Sessions,
    /// Sign-in attempts per client address (#1194).
    pub sign_in_limits: Arc<limits::RateLimits>,
    /// Reverse proxies in front that each append to `X-Forwarded-For`, so
    /// the per-address limit reads the client from there; 0 uses the
    /// connecting address ([`admission::client_key`]).
    pub proxy_hops: usize,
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
    /// Where uploads are staged before they are imported, one folder per
    /// user under it (§4's `u/<user-id>/uploads/` once row 8's data root
    /// lands).
    pub uploads_dir: PathBuf,
    /// [`files::MAX_UPLOAD_BYTES`], smaller in tests. With the upload's own
    /// size it bounds what the upload may decode to
    /// ([`files::decoded_limit`]).
    pub max_upload_bytes: u64,
    /// One upload decodes and imports at a time in the process; another
    /// waits its turn once its body is staged.
    pub upload_slot: Arc<tokio::sync::Semaphore>,
    /// [`files::UPLOAD_IDLE`], shorter in tests.
    pub upload_idle: Duration,
    /// The security headers every response carries.
    pub security: security::Headers,
}

impl AppState {
    /// A state over `registry`, with the default rate limits, no sign-in route, no origin pinned and
    /// the 5 s job rule.
    pub fn new(registry: Arc<WorkspaceRegistry>) -> Self {
        Self {
            registry,
            limits: Arc::new(limits::RateLimits::default()),
            sessions: auth::Sessions::default(),
            sign_in_limits: Arc::new(limits::RateLimits::new(
                admission::SIGN_IN_BURST,
                admission::SIGN_IN_PER_MINUTE,
            )),
            proxy_hops: 0,
            dev_user: None,
            supabase: None,
            origin: None,
            job_after: JOB_AFTER,
            uploads_dir: std::env::temp_dir().join("edytlab-server").join("uploads"),
            max_upload_bytes: files::MAX_UPLOAD_BYTES,
            upload_slot: Arc::new(tokio::sync::Semaphore::new(1)),
            upload_idle: files::UPLOAD_IDLE,
            security: security::Headers::default(),
        }
    }
}
