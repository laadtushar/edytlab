//! The shapes and helpers that the command bodies in `open_project` share with
//! the commands that call them: the answer to opening a project, the
//! batch-load report, the render warnings and the orphan sweep.
//!
//! They were defined in the desktop crate's `commands/` files, which
//! `open_project` imported from; moving them here is what lets that module live
//! in a crate with no Tauri in it (ADR 0012). The command files re-export
//! them, so `crate::commands::ProjectInfo` and the rest still resolve.

use serde::Serialize;
use session::{SessionNode, Store};

/// Information about an opened project, returned by `open_project` to
/// the frontend.
///
/// Keep this serializable shape stable: the corresponding TypeScript
/// interface in `apps/desktop/src/lib/tauri-bridge.ts` is
/// hand-mirrored. The integration test
/// `tests/commands_mock.rs::open_project_via_ipc_returns_project_info`
/// pins the JSON layout (`{path, head}`) so accidental drift trips CI.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProjectInfo {
    /// Absolute path of the project directory, as a string (PathBuf
    /// would serialise to the same shape on Unix but Windows paths
    /// containing non-UTF8 bytes are rejected — Phase 1 only supports
    /// UTF-8 project paths).
    pub path: String,
    /// Hex-encoded session head, or `None` if the store is empty.
    pub head: Option<String>,
}

/// A file `batch_load` could not add to the session, and why.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BatchLoadFailure {
    pub path: String,
    pub error: String,
}

/// What `batch_load` did: how many files became tracks, the head after
/// the last of them, every file that did not, and, for a file that loaded
/// only in part, what was left out (one line each, naming the file).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BatchLoadResult {
    pub tracks_loaded: usize,
    pub last_node_id: Option<String>,
    pub failures: Vec<BatchLoadFailure>,
    pub warnings: Vec<String>,
}

/// Where in the session a stored effect sits, as the window names it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenderWarningScope {
    /// A track's own chain: its index in the session (what the tools'
    /// `track` argument takes) and its name.
    Track { index: usize, name: String },
    /// A bus's chain.
    Bus { name: String },
    /// The master bus.
    Master,
}

/// Why the render leaves a stored effect out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RenderWarningReason {
    /// The effect exists, but this build cannot run it in a chain yet.
    NotYetStreamable,
    /// No effect of that kind exists.
    Unknown,
}

/// One switched-on effect in a stored chain that the render leaves out
/// (#520, #532).
///
/// The same finding as `audio_engine::effect_chain::SkippedEffect`, the one
/// the agent's render tools report, in a shape the window phrases for
/// itself: it names the place, the kind and the reason, and leaves the
/// sentence to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RenderWarning {
    pub scope: RenderWarningScope,
    /// Position in the stored chain, bypassed entries counted: the index
    /// `remove_effect` and `set_effect_bypassed` take.
    pub effect_index: usize,
    pub kind: String,
    pub reason: RenderWarningReason,
}

/// What a render leaves out (`tools::render::LeftOutEffect`), as the window
/// phrases it.
pub fn render_warnings(left_out: &[tools::render::LeftOutEffect]) -> Vec<RenderWarning> {
    use audio_engine::effect_chain::{ChainScope, KindSupport};
    left_out
        .iter()
        .cloned()
        .map(|skipped| RenderWarning {
            scope: match skipped.scope {
                ChainScope::Track { index, name } => RenderWarningScope::Track { index, name },
                ChainScope::Bus { name } => RenderWarningScope::Bus { name },
                ChainScope::Master => RenderWarningScope::Master,
            },
            effect_index: skipped.index,
            kind: skipped.kind,
            reason: match skipped.support {
                KindSupport::Unknown => RenderWarningReason::Unknown,
                // `Streamable` is never skipped; the engine's own sentence
                // folds everything else into "cannot run it yet" too.
                _ => RenderWarningReason::NotYetStreamable,
            },
        })
        .collect()
}

/// Remove derived audio no node names, as a project opens (#98).
///
/// Every open runs it with the project's live store's lock held (see
/// [`open_project_with`]): no edit can be half-way through writing a file
/// that its node does not name yet. The one exception is the default project
/// at startup (`lib.rs`), swept before it is shared because no turn can
/// exist yet. Only orphans:
/// audio that older history still names stays, because a replay cannot
/// yet be trusted to rebuild it. A failure costs disk, not work, so it is
/// logged.
pub fn sweep_orphaned_audio(store: &Store) {
    log_orphan_sweep(tools::reclaim::sweep_orphans(store));
}

/// [`sweep_orphaned_audio`] for the nodes the open has listed from `store`
/// (it lists them once, for this and for the repair of a copy).
pub fn sweep_orphaned_audio_listed(store: &Store, nodes: &[SessionNode]) {
    log_orphan_sweep(tools::reclaim::sweep_orphans_listed(store, nodes));
}

fn log_orphan_sweep(swept: std::io::Result<tools::reclaim::SweepReport>) {
    match swept {
        Ok(r) if r.removed_files > 0 || r.removed_stale_staging > 0 => tracing::info!(
            removed = r.removed_files,
            freed_bytes = r.freed_bytes,
            stale_staging = r.removed_stale_staging,
            "removed derived audio no node names, and writers' day-old staging files"
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "orphaned-audio sweep failed"),
    }
}
