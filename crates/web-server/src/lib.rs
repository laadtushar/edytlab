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
//! `GET /api/exports/{name}`.
//!
//! Not here yet: the event stream (row 4) and more than one workspace
//! (row 8). Until row 8 the process
//! serves one [`Workspace`], owned by one user, which is §1's v1 limit of one
//! workspace per process.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use app_core::state::Workspace;

/// Sessions, the `require_user` layer and the dev sign-in.
pub mod auth;
/// `POST /api/cmd/{name}`: arguments, statuses and the 5-second job rule.
pub mod cmd;
/// The file route, uploads and export downloads (ADR 0013 §2, §7).
pub mod files;
/// [`host::ServerHost`], the `Host` the commands run against here.
pub mod host;
/// The one route table and the router built from it.
pub mod routes;

pub use host::ServerHost;
pub use routes::router;

/// How long a command may run before its request is answered `202` and the
/// result is sent as a `job://done` event instead (§2).
pub const JOB_AFTER: Duration = Duration::from_secs(5);

/// What every request handler shares.
#[derive(Clone)]
pub struct AppState {
    /// The one workspace this process serves (§1, v1).
    pub workspace: Workspace,
    /// The user who owns [`AppState::workspace`]; anyone else signed in is
    /// refused with 403.
    pub owner: String,
    /// The host the workspace's commands send events and grants through.
    pub host: Arc<ServerHost>,
    /// The signed-in sessions.
    pub sessions: auth::Sessions,
    /// Whether `POST /auth/dev-login` signs anyone in as [`AppState::owner`].
    /// Only the binary's `--dev-user`, which binds loopback only, turns it on.
    pub dev_login: bool,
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
}

impl AppState {
    /// A state serving `workspace` to `owner`, with no sign-in route, no
    /// origin pinned and the 5 s job rule.
    pub fn new(workspace: Workspace, owner: impl Into<String>) -> Self {
        Self {
            workspace,
            owner: owner.into(),
            host: Arc::new(ServerHost::default()),
            sessions: auth::Sessions::default(),
            dev_login: false,
            origin: None,
            job_after: JOB_AFTER,
            uploads_dir: std::env::temp_dir().join("edytlab-server").join("uploads"),
            max_upload_bytes: files::MAX_UPLOAD_BYTES,
            upload_slot: Arc::new(tokio::sync::Semaphore::new(1)),
            upload_idle: files::UPLOAD_IDLE,
        }
    }
}
