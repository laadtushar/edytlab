//! Which tools a launch mode serves (ADR 0010, section 1). `edytlab-mcp`
//! re-exports this module as `mcp_server::tier`; the web server serves
//! `web()`, `FULL` plus `transcribe`, from it (ADR 0013 §7).
//!
//! The tiers are lists pinned by name, as `READ_ONLY` and `OFF_LOCK` are in
//! `crates/tools/tests`. A tool is in no tier until someone classifies it, so
//! a new tool cannot reach a lower tier by being forgotten.

use std::fmt;
use std::str::FromStr;

/// What a launch lets the outside agent do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// The tools that do not mutate, served over a read-only store.
    Read,
    /// `Read` plus the mutating tools that stay inside the project: each
    /// appends a session node and writes only the project's own audio
    /// folders and caches, so every edit is undoable. The default. It holds
    /// the project's cross-process lock for the life of the server.
    #[default]
    Edit,
    /// `Edit` plus the tools that write a file the caller names (only inside
    /// the project's `exports/` and any `--export-dir`) and the two that
    /// rewrite or move history. Never the default. Holds the project's lock
    /// like `edit`.
    Full,
}

/// The `read` tier, alphabetical. `crates/tools/tests/read_only_tools.rs`
/// pins the registry's non-mutating tools by name; `crates/mcp-server/tests/tiers.rs`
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

/// What `edit` adds to `read`, alphabetical: mutating tools that append a
/// node and write nothing outside the project's own folders. Pinned by name;
/// a tool is in no tier until someone lists it here, so a new tool cannot
/// reach `edit` by being forgotten. `crates/mcp-server/tests/tiers.rs` checks that every name
/// is registered and mutating, and that each tool left out is one the ADR
/// puts in `full` or in no tier.
///
/// Left out on purpose, with the tier the ADR gives them (`full` is `FULL`):
/// - writes to a file the caller names (`full`): `export_multiple`,
///   `export_recipe`, `export_transcript`, `render_final`;
/// - rewrites or drops history (`full`): `compact_session`, `revert_to`;
/// - `batch_apply`, `apply_recipe`: no tier in v1 (paths inside a recipe);
/// - `transcribe`: it may need a speech model, which the app downloads, and
///   this server makes no outbound request.
///
/// `fork_node`, `name_node` and `separate_stems` are in (owner, 2026-12-18).
/// `separate_stems` never downloads its model: without the one the user
/// downloaded in edytlab it answers with a tool error that says so.
pub const EDIT: [&str; 93] = [
    "add_effect",
    "add_markers",
    "add_track",
    "align_end_to_end",
    "align_to_beat",
    "apply_diff",
    "change_speed",
    "click_removal",
    "compressor",
    "copy_region",
    "create_bus",
    "crossfade",
    "cut_range",
    "cut_words",
    "de_esser",
    "declip",
    "delete_markers",
    "distortion",
    "duck_under_speech",
    "duplicate_track",
    "echo",
    "edit_at_markers",
    "edit_markers",
    "eq",
    "fade",
    "fork_node",
    "gain",
    "generate_chirp",
    "generate_click_track",
    "generate_dtmf",
    "generate_noise",
    "generate_tone",
    "high_pass_filter",
    "import_labels",
    "insert_silence",
    "invert",
    "join_clips",
    "label",
    "leveler",
    "limiter",
    "load",
    "low_pass_filter",
    "mix_to_new_track",
    "mono_to_stereo",
    "move_clip",
    "mute_all_tracks",
    "mute_track",
    "name_node",
    "noise_gate",
    "noise_reduction",
    "normalize",
    "normalize_loudness",
    "notch_filter",
    "paste_region",
    "paulstretch",
    "phaser",
    "pitch_shift",
    "punch_in",
    "remove_clip",
    "remove_effect",
    "remove_fillers",
    "remove_send",
    "remove_track",
    "rename_track",
    "reorder_effects",
    "reorder_tracks",
    "repair_span",
    "repeat_selection",
    "resample_track",
    "reverb",
    "reverse",
    "separate_stems",
    "set_clip_envelope",
    "set_effect_bypassed",
    "set_effect_params",
    "set_pan",
    "set_send",
    "set_sync_lock",
    "set_track_gain",
    "silence_region",
    "solo_track",
    "split_by_speaker",
    "split_clip",
    "stereo_to_mono",
    "stereo_widener",
    "time_shift",
    "time_stretch",
    "transcript_to_markers",
    "tremolo",
    "trim",
    "truncate_silence",
    "vocal_reduction",
    "wah_wah",
];

/// What `full` adds to `edit`, alphabetical. Pinned by name like the others:
/// a tool is in no tier until it is listed. `crates/mcp-server/tests/tiers.rs` checks every name
/// is registered and mutating, and that what is in neither `edit` nor `full`
/// is the pinned `NOT_IN_FULL` list.
///
/// - writes to a file the caller names: `export_multiple`, `export_recipe`,
///   `export_transcript`, `render_final`. The resolver sends each only to
///   `<project>/exports/` or an `--export-dir` (`confine::WRITE_PATH_ARGS`,
///   `WRITE_DIR_ARGS`);
/// - rewrites or moves history: `compact_session`, `revert_to`.
///
/// Still in no tier: `batch_apply` and `apply_recipe` (their paths come from
/// inside a recipe, which a pre-dispatch check cannot see) and `transcribe`
/// (it may need a speech model, which the app downloads, and this server
/// makes no outbound request).
pub const FULL: [&str; 6] = [
    "compact_session",
    "export_multiple",
    "export_recipe",
    "export_transcript",
    "render_final",
    "revert_to",
];

/// What the web server serves beyond `full` (ADR 0013 §7): `transcribe`, whose `path` the
/// resolver confines as a read (`confine::READ_PATH_ARGS`). The server keeps its own models,
/// so the reason `edytlab-mcp` leaves it out does not hold there. `batch_apply` and
/// `apply_recipe` stay out on the web too.
pub const WEB_EXTRA: [&str; 1] = ["transcribe"];

/// The tools the web server registers: `full`, then [`WEB_EXTRA`].
pub fn web() -> Vec<&'static str> {
    let mut names = Mode::Full.tools();
    names.extend(WEB_EXTRA);
    names
}

impl Mode {
    /// The names this mode serves: the `read` tier, then for `edit` the
    /// `edit` additions, then for `full` the `full` additions.
    pub fn tools(self) -> Vec<&'static str> {
        let mut names = READ.to_vec();
        if matches!(self, Mode::Edit | Mode::Full) {
            names.extend(EDIT);
        }
        if self == Mode::Full {
            names.extend(FULL);
        }
        names
    }

    /// Whether this mode holds the project's cross-process lock (it can
    /// write); `read` opens per call and holds nothing.
    pub fn writes(self) -> bool {
        self != Mode::Read
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mode::Read => f.write_str("read"),
            Mode::Edit => f.write_str("edit"),
            Mode::Full => f.write_str("full"),
        }
    }
}

impl FromStr for Mode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "read" => Ok(Mode::Read),
            "edit" => Ok(Mode::Edit),
            "full" => Ok(Mode::Full),
            other => Err(format!(
                "unknown mode `{other}`: expected read, edit or full"
            )),
        }
    }
}
