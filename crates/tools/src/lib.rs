//! Tool dispatcher (Phase 1, M07).
//!
//! Defines the [`Tool`] trait, the [`ToolDispatcher`] registry, and the
//! [`ToolContext`] handed to tools at invocation time. Individual tools
//! land in `tool/` in subsequent milestones (M08, M09).
//!
//! Schemas exported by this crate match the **Anthropic tool-use** shape:
//!
//! ```json
//! {
//!   "name": "tool_name",
//!   "description": "...",
//!   "input_schema": {
//!     "type": "object",
//!     "properties": { ... },
//!     "required": [ ... ]
//!   }
//! }
//! ```
//!
//! The dispatcher validates incoming `args` against each tool's
//! `input_schema` *before* calling [`Tool::invoke`], so individual tool
//! implementations can assume their inputs already conform to the
//! advertised schema.

/// One memory budget for the decoded audio a server holds: uploads and model
/// jobs (#1188); no budget on the desktop.
pub mod audio_budget;
/// The path resolver a server runs before dispatch: reads confined to the
/// project and import roots, writes to `exports/` and export roots (ADR 0010
/// §3). `edytlab-mcp` uses [`confine::Roots`]; the web server confines its
/// agent with [`confine::Guard`] (ADR 0013 §7).
pub mod confine;
/// Process-wide usage totals an operator reads in a server's log (#1358):
/// constant names only, never user data.
pub mod counters;
pub mod destination;
pub mod dispatcher;
pub mod edit_slot;
/// One heavy model job at a time on a server, a memory floor and each user's
/// daily allowance (#1188, #1189); free and unchecked on the desktop.
pub mod line;
pub mod ml_permit;
pub mod names;
/// How long an edit's result may be, checked before it is allocated: one
/// ceiling for every tool that grows audio (24 h, lower on a server).
pub mod output_size;
pub mod peaks;
pub mod preview_cache;
pub mod progress;
pub mod provenance;
pub mod recipe;
pub mod reclaim;
pub mod rederive;
pub mod render;
pub mod repair;
pub mod schema;
pub mod session_lines;
pub mod shared;
/// The tool tiers a server serves, pinned by name (ADR 0010 §1).
pub mod tiers;
pub mod tool;
pub mod util;
pub mod view;
/// A file the user named is written whole or not at all.
pub mod whole_file;
/// The storage check before every tool that writes, inside one command, on
/// the hosted server; unchecked on the desktop.
pub mod write_gate;

pub use dispatcher::{
    Prepared, Tool, ToolContext, ToolDispatcher, READS_OUTSIDE_THE_SESSION,
    READS_RANGE_FROM_MESSAGE, SNAPS_FROM_MESSAGE, SNAP_MARKER,
};
pub use peaks::{lane_peaks, lane_peaks_wav_only, wav_length, LanePeaks, LaneWindow};
pub use preview_cache::{Hit as PreviewHit, PreviewCache};
pub use provenance::{derived_dir, verify_chain, Problem};
pub use recipe::{Recipe, RecipeStep, RECIPE_STEP_TOOLS};
pub use shared::{Dispatched, Shared, OFF_LOCK_ATTEMPTS};
pub use util::range_resolver::{resolve as resolve_range, Range, RangeError};
pub use view::{SetupModel, SetupProblem, SpectrumPoint, ToolView};

/// A track's audio as one file on the session's time axis, for callers
/// outside this crate that need something to draw. Re-exported rather
/// than made module-public so the rest of `tool::util` stays internal.
pub use tool::util::{
    admit_project_branch, admit_project_state, with_project_limits, SERVER_MAX_BUSES,
    SERVER_MAX_CLIPS, SERVER_MAX_EFFECTS_PER_CHAIN, SERVER_MAX_LABELS, SERVER_MAX_SENDS_PER_TRACK,
    SERVER_MAX_TRACKS,
};
pub use tool::util::{
    clip_frames_to_seconds, clip_source_rate, flatten_track_file, flattened_track_path,
    flattened_track_wav, head_state, lane_audio_path, lane_needs_flatten, seconds_to_clip_frames,
    track_take_format, FlattenError,
};

/// Result returned by an individual tool invocation.
///
/// Maps directly to Anthropic's tool-use response shape: [`ToolResult::Ok`]
/// becomes a successful `tool_result` content block, while
/// [`ToolResult::Error`] becomes a `tool_result` with `is_error: true` so
/// the model can recover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolResult {
    Ok(serde_json::Value),
    Error(String),
}

/// Audio on the clipboard, with the format it was captured in (#239).
///
/// It used to be a bare `Vec<f32>` — interleaved samples with no rate or
/// channel count attached. `paste_region` therefore had nothing to
/// compare against and spliced the buffer using the *destination*
/// track's stride, so copying two seconds of stereo into a mono track
/// inserted four seconds of alternating left/right samples and returned
/// `Ok`. `copy_region` already knew the source format at capture time;
/// the paste simply could not see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Clipboard {
    /// Interleaved samples, `channels` per frame.
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl Clipboard {
    /// Frames, as opposed to samples.
    pub fn frames(&self) -> usize {
        self.samples.len() / (self.channels.max(1) as usize)
    }
}

/// Errors raised by the dispatcher itself, distinct from tool-level
/// failures (which are surfaced as [`ToolResult::Error`]).
#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    #[error("unknown tool: {0}")]
    Unknown(String),

    #[error("schema validation failed: {0}")]
    SchemaValidation(String),

    #[error("malformed tool schema for {tool}: {reason}")]
    MalformedToolSchema { tool: String, reason: String },

    /// The tool exists but this turn is not allowed to run it (#238).
    ///
    /// Distinct from [`DispatchError::Unknown`] on purpose: the agent
    /// loop turns this into a tool error the model can read and adapt
    /// to, and conflating it with "no such tool" would send the model
    /// hunting for a spelling mistake instead.
    #[error("tool `{0}` is not enabled for this turn")]
    NotPermitted(String),
}

pub type Result<T> = std::result::Result<T, DispatchError>;
