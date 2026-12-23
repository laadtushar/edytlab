//! `workspace_status`: what the user's workspace is doing, for a page that
//! (re)loads mid-work (ADR 0013 §2, #1189).
//!
//! A command only the server has: the desktop knows its own state, so it is
//! not in [`app_core::registry`]. [`crate::cmd::invoke`] answers it before
//! the registry. It reads without holding the workspace, so a page that asks
//! does not keep an idle workspace from being evicted.
//!
//! The answer:
//!
//! ```json
//! {
//!   "open": true,
//!   "turn": false,
//!   "render": true,
//!   "planWaiting": false,
//!   "jobs": [{"job": "…", "command": "render_range", "seconds": 7,
//!             "queue": {"kind": "render", "position": 1}}],
//!   "renderLine": {"waiting": 2},
//!   "aiAudioLine": {"running": 1, "waiting": 0},
//!   "usage": {"render": {"used": 30.0, "left": 1170.0, "budget": 1200.0}, …}
//! }
//! ```
//!
//! `queue.position` is 0 once the job runs; `usage` is in seconds: of
//! audio for the AI audio meters, of work for `render` (render time,
//! #1376), `import` (time uploads spent importing, #1286) and `editing`
//! (#1340); `left`
//! and `budget` null for a meter with no limit. `aiAudioLine` is the
//! process's one line for stems, transcription and diarization
//! (`tools::ml_permit`, #1188), shared by every user; null before the
//! server configures it.

use serde_json::{json, Value};

use crate::limits::Exclusive;
use crate::AppState;

/// The command's name.
pub const WORKSPACE_STATUS: &str = "workspace_status";

/// Whether `name` is a command this server answers itself.
pub fn is_server_command(name: &str) -> bool {
    name == WORKSPACE_STATUS
}

/// `user`'s status.
pub fn workspace_status(state: &AppState, user: &str) -> Value {
    let entry = state.registry.peek(user);
    let (open, plan_waiting, jobs) = match &entry {
        Some(entry) => (
            entry.workspace().store_handle().is_some(),
            entry.workspace().plan_gate.is_waiting(),
            entry.host().jobs(),
        ),
        None => (false, false, Vec::new()),
    };
    json!({
        "open": open,
        "turn": state.limits.is_running(user, Exclusive::Turn),
        "render": state.limits.is_running(user, Exclusive::Render),
        "planWaiting": plan_waiting,
        "jobs": jobs,
        "renderLine": {"waiting": state.renders.waiting()},
        "aiAudioLine": tools::ml_permit::queue_state()
            .map(|q| json!({"running": q.running, "waiting": q.waiting})),
        "usage": state.usage.status(user),
    })
}
