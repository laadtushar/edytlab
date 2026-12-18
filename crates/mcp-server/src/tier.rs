//! Which tools a launch mode serves (ADR 0010, section 1).
//!
//! The tiers are lists pinned by name, as `READ_ONLY` and `OFF_LOCK` are in
//! `crates/tools/tests`. A tool is in no tier until someone classifies it, so
//! a new tool cannot reach a lower tier by being forgotten.

use std::fmt;
use std::str::FromStr;

/// What a launch lets the outside agent do. Stage 1 serves `Read` only; the
/// `edit` and `full` tiers arrive with the cross-process lock (stage 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The tools that do not mutate, served over a read-only store.
    Read,
}

/// The `read` tier, alphabetical. `crates/tools/tests/read_only_tools.rs`
/// pins the registry's non-mutating tools by name; `tests/tiers.rs` here
/// checks this list against both that file and the registry, so changing one
/// without the other fails.
pub const READ: [&str; 13] = [
    "analyze_track",
    "audition_effect",
    "compare_nodes",
    "diarize",
    "export_labels",
    "find_markers",
    "list_session",
    "measure",
    "plot_spectrum",
    "render_preview",
    "select_region",
    "silence_finder",
    "storage_report",
];

impl Mode {
    /// The names this mode serves.
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Mode::Read => &READ,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mode::Read => f.write_str("read"),
        }
    }
}

impl FromStr for Mode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "read" => Ok(Mode::Read),
            "edit" | "full" => Err(format!(
                "--mode {s} is not available yet: it needs the lock that keeps the window and \
                 this server from writing one project at once (ADR 0010, stage 2). Use \
                 --mode read."
            )),
            other => Err(format!(
                "unknown mode `{other}`: expected read (edit and full arrive in a later stage)"
            )),
        }
    }
}
