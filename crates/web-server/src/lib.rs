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
//! rate and work in flight ([`limits`]). Each user's API keys and provider
//! settings are sealed in their config folder under the server's key file
//! ([`secrets`], #1185). Each user also has a daily audio budget
//! ([`usage`]); renders wait in one line per process and a queued job's
//! place goes out as `job://queued` ([`queue`]). `workspace_status`, a
//! command only this server has, reports all of that ([`status`]).
//!
//! Row 10 adds sign-in through Supabase Auth: `POST /auth/session` verifies
//! the browser's Supabase access token ([`supabase`]) and starts a session
//! whose user id is the token's `sub`.
//!
//! `GET /api/events` streams the workspace's events, with a ring that
//! replays what a reconnecting browser missed ([`events`], row 4).
//!
//! Open sign-up's limits (#1194) and account deletion (#1195): new accounts
//! are admitted up to a cap, then wait; writes stop server-wide past a disk
//! high-water mark; sign-in is limited per client address ([`admission`]);
//! `GET /api/account` says where a user stands and `POST
//! /api/account/delete` deletes everything of theirs ([`account`]).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// `GET /api/account` and `POST /api/account/delete`.
pub mod account;
/// The account cap and waitlist, the disk high-water mark, tombstones.
pub mod admission;
/// `GET /api/archive`: the whole-project download (#1389).
pub mod archive;
/// Sessions, the `require_user` layer and the dev sign-in.
pub mod auth;
/// `POST /api/cmd/{name}`: arguments, statuses and the 5-second job rule.
pub mod cmd;
/// Usage counts in the server's own log (#1358).
pub mod counters;
/// `GET /api/events`: the workspace's events as SSE, with a replay ring.
pub mod events;
/// The file route, uploads and export downloads (ADR 0013 §2, §7).
pub mod files;
/// [`host::ServerHost`], the `Host` the commands run against here.
pub mod host;
/// Per-user rate limits and work in flight.
pub mod limits;
/// The log never holds a user id: each is replaced by a per-process tag (#1361).
pub mod log_scrub;
/// Each user's allowance for the AI audio tools, over the usage ledger.
pub mod ml_meter;
/// The process's own open-file limit, raised at start.
pub mod open_files;
/// Which commands the web serves (§8); refuses by default.
pub mod policy;
/// Projects as ids under each user's folder (#1187).
pub mod projects;
/// The line renders wait in, and `job://queued`.
pub mod queue;
/// The per-user storage quota.
pub mod quota;
/// Live workspaces per user, idle eviction and per-user folders.
pub mod registry;
/// The one route table and the router built from it.
pub mod routes;
/// Each user's API keys and provider settings, sealed under the server's key file.
pub mod secrets;
/// CSP, HSTS and `nosniff` on every response (§7, #1192).
pub mod security;
/// A stand-in for the model, for the browser suite's build only.
#[cfg(feature = "stand-in-model")]
pub mod stand_in_model;
/// `workspace_status`, a command only the server has.
pub mod status;
/// Supabase Auth access tokens, verified locally.
pub mod supabase;
/// Each user's daily audio budget, per meter.
pub mod usage;
/// The built web app: `index.html` and its hashed assets (#1192).
pub mod web;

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
    /// Refused sign-ins, summarised in the log rather than a line each (#1366).
    pub refused_sign_ins: Arc<auth::RefusedSignIns>,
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
    /// Each user's audio used today, against the daily budgets.
    pub usage: Arc<usage::UsageLedger>,
    /// The running whole-project downloads and what the server sent today
    /// (#1389).
    pub downloads: Arc<archive::Downloads>,
    /// The line the window's renders wait in, one process-wide.
    pub renders: Arc<queue::JobQueue>,
    /// Where uploads are staged before they are imported, one folder per
    /// user under it (§4's `u/<user-id>/uploads/` once row 8's data root
    /// lands).
    pub uploads_dir: PathBuf,
    /// [`files::MAX_UPLOAD_BYTES`], smaller in tests. With the upload's own
    /// size it bounds what the upload may decode to
    /// ([`files::decoded_limit`]).
    pub max_upload_bytes: u64,
    /// One upload decodes and imports at a time in the process; another
    /// waits its turn once its body is staged. Keep it at one permit: the
    /// daily import allowance (#1286) reads a user's time left when their
    /// import starts and records what it used afterwards, which is exact only
    /// while one user's imports run one after another. With more permits,
    /// reserve the allowance when the slot is taken instead.
    pub upload_slot: Arc<tokio::sync::Semaphore>,
    /// [`files::UPLOAD_IDLE`], shorter in tests.
    pub upload_idle: Duration,
    /// The longest an upload's decode may run ([`files::MAX_DECODE_TIME`]),
    /// shorter in tests. Most uploads get far less: [`files::decode_budget`].
    pub max_decode_time: Duration,
    /// The security headers every response carries.
    pub security: security::Headers,
    /// The browser build to serve at `/` and `/assets/` ([`web`]); none
    /// means both answer 404.
    pub web_root: Option<PathBuf>,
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
            refused_sign_ins: Arc::new(auth::RefusedSignIns::default()),
            proxy_hops: 0,
            dev_user: None,
            supabase: None,
            origin: None,
            job_after: JOB_AFTER,
            usage: Arc::new(usage::UsageLedger::default()),
            downloads: Arc::new(archive::Downloads::default()),
            renders: Arc::new(queue::JobQueue::new(
                "render",
                tools::render::MAX_CONCURRENT_RENDERS,
            )),
            uploads_dir: std::env::temp_dir().join("edytlab-server").join("uploads"),
            max_upload_bytes: files::MAX_UPLOAD_BYTES,
            upload_slot: Arc::new(tokio::sync::Semaphore::new(1)),
            upload_idle: files::UPLOAD_IDLE,
            max_decode_time: files::MAX_DECODE_TIME,
            security: security::Headers::default(),
            web_root: None,
        }
    }
}
