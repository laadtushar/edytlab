//! Which commands the web serves (ADR 0013 §8). Refuses by default.
//!
//! A command reaches the web only once someone has decided it is safe
//! there: it has a line in [`COMMANDS`]. Every other command answers `501` with a
//! reason before the registry runs it, so a family that moves into the
//! registry stays refused until its lines are added here. A line also says
//! what the command does to storage, the load it puts on the server and the
//! paths it takes, so the quota, the rate limits and the path checks all read
//! it rather than lists of their own. [`OFF`] holds the
//! §8 commands with the reason the web gives for each, so moving one of them
//! never serves it by accident; `tests/web_policy.rs` checks both lists
//! against the registry.

/// Whether the web runs a command, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// The registry runs it.
    Served,
    /// The web answers `501` with this reason.
    Off(&'static str),
}

/// What an unlisted command answers.
pub const NOT_CLEARED: &str = "this command is not served on the web yet";

const RECORDING: &str = "recording uses the server's sound device; record in the browser instead";
const CHATGPT: &str = "the ChatGPT plan sign-in needs a local browser and is off on the web";
const MODELS: &str = "models are provided by the server";
const PLUGINS: &str = "installing plugins is off on the web";
const CRASH_REPORTS: &str = "crash reports are kept by the server, not written per user";
const PATHS: &str = "this command takes a path on the server; the web uses project ids";
const BASE_URL: &str =
    "listing a provider's models reads its stored base URL; not served on the web yet";
const STDIO_MCP: &str = "MCP servers that run a command are off on the web";
const BUNDLED_SKILLS: &str = "bundled skills are installed when the account is created";

/// What a served command does to the user's storage. A command that only
/// reads or frees space still runs over the quota and past the disk mark;
/// one that may grow either is refused there (507).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disk {
    /// Writes nothing the quota counts.
    Reads,
    /// Leaves the user's files smaller: it deletes, or rewrites a small
    /// file shorter (`delete_mcp_server` saves the shorter list).
    Frees,
    /// May write new files or make one larger.
    Grows,
}

/// The load a served command puts on the server, which picks the limits it
/// is charged against ([`crate::limits::Ask`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// Only the request rate.
    Light,
    /// Sends a key to a provider to test it: also the daily key-test count.
    KeyTest,
    /// An agent turn: one at a time per user.
    Turn,
    /// A render: one at a time per user, the daily render budget and the
    /// process's render line.
    Render,
}

/// Which paths a served command may take, narrowed by
/// [`Served::check_args`] before the registry runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paths {
    /// None.
    NoPath,
    /// Only files the page uploaded into the open project (`batch_load`).
    UploadedOnly,
    /// One file in the open project's exports folder (`render_range`).
    ExportOnly,
}

/// One command's line in [`COMMANDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    disk: Disk,
    load: Load,
    paths: Paths,
}

/// A served command's line.
pub const fn serve(disk: Disk, load: Load, paths: Paths) -> Rule {
    Rule { disk, load, paths }
}

use Disk::{Frees, Grows, Reads};
use Load::{KeyTest, Light, Render, Turn};
use Paths::{ExportOnly, NoPath, UploadedOnly};

/// Every command the web runs, with what it does to the user's storage,
/// the load it puts on the server and the paths it may take. A name joins
/// this table in the PR that moves its body into the registry, and only if
/// §8 counts it "served as it is". The three facts have their own types and
/// no defaults, so leaving one out or swapping two does not compile.
pub const COMMANDS: &[(&str, Rule)] = &[
    // history
    ("get_session_head", serve(Reads, Light, NoPath)),
    ("get_node", serve(Reads, Light, NoPath)),
    ("get_graph", serve(Reads, Light, NoPath)),
    ("set_head_to", serve(Grows, Light, NoPath)),
    ("rename_node", serve(Grows, Light, NoPath)),
    // markers
    ("add_marker", serve(Grows, Light, NoPath)),
    ("remove_marker", serve(Grows, Light, NoPath)),
    ("update_marker", serve(Grows, Light, NoPath)),
    ("list_markers", serve(Reads, Light, NoPath)),
    // skills: the user's own skill library, kept per user (ADR 0013 §8)
    ("list_skills", serve(Reads, Light, NoPath)),
    ("read_skill", serve(Reads, Light, NoPath)),
    ("upsert_skill", serve(Grows, Light, NoPath)),
    ("delete_skill", serve(Frees, Light, NoPath)),
    ("list_capabilities", serve(Reads, Light, NoPath)),
    // tracks and clips: edits by track and clip index inside the open
    // project, no path argument
    ("list_tracks", serve(Reads, Light, NoPath)),
    // a lane's outline by track index: clips checked against the project's
    // store, a new flattened copy charged to the render meter and refused
    // over quota, WAV only, replies capped, no paths in errors (#1245); and
    // list_tracks writes nothing, so the meter sees every flatten (#1281)
    ("get_lane_peaks", serve(Grows, Light, NoPath)),
    ("set_track_gain", serve(Grows, Light, NoPath)),
    ("set_track_pan", serve(Grows, Light, NoPath)),
    ("set_track_muted", serve(Grows, Light, NoPath)),
    ("set_track_soloed", serve(Grows, Light, NoPath)),
    ("rename_track", serve(Grows, Light, NoPath)),
    ("remove_track", serve(Grows, Light, NoPath)),
    ("duplicate_track", serve(Grows, Light, NoPath)),
    ("set_sync_lock", serve(Grows, Light, NoPath)),
    ("get_sync_lock", serve(Reads, Light, NoPath)),
    ("set_clip_envelope", serve(Grows, Light, NoPath)),
    ("move_clip", serve(Grows, Light, NoPath)),
    ("remove_clip", serve(Grows, Light, NoPath)),
    // transcript: track and word indexes only; a cut runs through the
    // dispatcher, which is confined to the user's projects (#1191)
    ("get_transcript", serve(Reads, Light, NoPath)),
    ("cut_transcript_words", serve(Grows, Light, NoPath)),
    // project details, view and head trail: the open project's own
    // metadata files, no path argument; set_project_meta bounds what it keeps
    ("get_project_meta", serve(Reads, Light, NoPath)),
    ("set_project_meta", serve(Grows, Light, NoPath)),
    ("get_view_state", serve(Reads, Light, NoPath)),
    ("save_view_state", serve(Grows, Light, NoPath)),
    ("get_head_trail", serve(Reads, Light, NoPath)),
    ("save_head_trail", serve(Grows, Light, NoPath)),
    // chat: the turn and its plan card, selection and cancel act on the
    // caller's own workspace; the agent runs on the user's own key against
    // the provider's fixed host (#1185) and its tools go through the
    // confined dispatcher (#1191)
    ("send_message", serve(Grows, Turn, NoPath)),
    ("set_plan_first", serve(Grows, Light, NoPath)),
    ("get_plan_first", serve(Reads, Light, NoPath)),
    ("reject_plan", serve(Grows, Light, NoPath)),
    ("approve_plan", serve(Grows, Light, NoPath)),
    ("set_selection_context", serve(Grows, Light, NoPath)),
    ("cancel_long_running_tool", serve(Reads, Light, NoPath)),
    // MCP servers: the user's own registration file, kept per user. Adding
    // or restarting one stays off (`STDIO_MCP`); listing, reading and
    // removing an entry start nothing.
    ("list_mcp_servers", serve(Reads, Light, NoPath)),
    ("read_mcp_server", serve(Reads, Light, NoPath)),
    ("delete_mcp_server", serve(Frees, Light, NoPath)),
    // Memory: the agent's notes, one file per fixed scope in the user's own
    // config folder. The scope is a name from a fixed list, never a path.
    ("read_memory", serve(Reads, Light, NoPath)),
    ("write_memory", serve(Grows, Light, NoPath)),
    // Provider settings: the user's own keys and choices, sealed per user
    // (#1185). Saving and testing take a provider at its own address only:
    // the server's workspaces refuse a base URL, Ollama and the ChatGPT
    // plan (`AgentSettings::offer_fixed_hosts_only`), and neither repeats
    // the key. Listing a provider's models stays off (`BASE_URL`).
    ("save_provider_settings", serve(Grows, Light, NoPath)),
    ("test_api_key_for", serve(Grows, KeyTest, NoPath)),
    ("get_base_url_for", serve(Reads, Light, NoPath)),
    ("default_base_url_for", serve(Grows, Light, NoPath)),
    ("get_effort_for", serve(Reads, Light, NoPath)),
    ("has_api_key", serve(Reads, Light, NoPath)),
    ("has_api_key_for", serve(Reads, Light, NoPath)),
    ("get_keychain_persistence", serve(Reads, Light, NoPath)),
    ("clear_api_key_for", serve(Grows, Light, NoPath)),
    ("test_api_key", serve(Grows, KeyTest, NoPath)),
    ("list_providers", serve(Reads, Light, NoPath)),
    ("get_active_provider", serve(Reads, Light, NoPath)),
    ("get_active_model", serve(Reads, Light, NoPath)),
    // Agent profiles: one file per name in the user's own config folder. A
    // name is 1-64 ASCII letters, digits, `-` or `_` (`agent_profile_path`).
    ("list_agent_profiles", serve(Reads, Light, NoPath)),
    ("read_agent_profile", serve(Reads, Light, NoPath)),
    ("upsert_agent_profile", serve(Grows, Light, NoPath)),
    ("delete_agent_profile", serve(Frees, Light, NoPath)),
    ("get_active_agent_profile", serve(Reads, Light, NoPath)),
    ("set_active_agent_profile", serve(Grows, Light, NoPath)),
    // The operator's read-only resources folder (`--resources-dir`): templates
    // are found by the name inside each file, never by a path the page sends.
    ("list_templates", serve(Reads, Light, NoPath)),
    ("apply_template", serve(Grows, Light, NoPath)),
    ("third_party_notices", serve(Reads, Light, NoPath)),
    // import: only files already uploaded into the open project; see
    // [`Served::check_args`].
    ("batch_load", serve(Grows, Light, UploadedOnly)),
    // render: the transport's preview, its warnings, and an export, which
    // writes only into the open project's exports folder; see
    // [`Served::check_args`].
    ("render_preview", serve(Grows, Render, NoPath)),
    ("get_render_warnings", serve(Reads, Light, NoPath)),
    ("render_range", serve(Grows, Render, ExportOnly)),
    // A/B compare: its renders are counted against the user's daily render
    // budget and held as the user's one render at a time (#1215).
    ("prepare_compare", serve(Grows, Render, NoPath)),
    ("end_compare", serve(Grows, Light, NoPath)),
    ("accept_b", serve(Grows, Light, NoPath)),
];

/// The names in [`COMMANDS`], in its order, built from it at compile time.
pub const SERVED: &[&str] = &SERVED_NAMES;

const SERVED_NAMES: [&str; COMMANDS.len()] = {
    let mut names = [""; COMMANDS.len()];
    let mut i = 0;
    while i < COMMANDS.len() {
        names[i] = COMMANDS[i].0;
        i += 1;
    }
    names
};

/// The §8 commands the web refuses, each with its reason. The commands that take
/// a path and the one that reads a base URL are restricted rather than off in §8;
/// they stay here until their argument checks are built.
pub const OFF: &[(&str, &str)] = &[
    ("start_recording", RECORDING),
    ("stop_recording", RECORDING),
    ("timer_record", RECORDING),
    ("cancel_timer_record", RECORDING),
    ("punch_record", RECORDING),
    ("cancel_punch_record", RECORDING),
    ("get_recording_latency", RECORDING),
    ("set_recording_latency", RECORDING),
    ("calibrate_recording_latency", RECORDING),
    ("cancel_recording_latency", RECORDING),
    ("interrupted_takes", RECORDING),
    ("resolve_interrupted_take", RECORDING),
    ("chatgpt_status", CHATGPT),
    ("chatgpt_sign_in", CHATGPT),
    ("chatgpt_cancel_sign_in", CHATGPT),
    ("chatgpt_sign_out", CHATGPT),
    ("chatgpt_forget_registration", CHATGPT),
    ("chatgpt_take_pending_message", CHATGPT),
    ("open_chatgpt_usage", CHATGPT),
    // The model download command is left off this list on purpose: only the
    // user's click may name it (#383, ml-pipeline's only_the_user_downloads
    // test). It is not moved, so the web refuses it as not cleared anyway.
    ("cancel_ml_model_download", MODELS),
    ("remove_ml_model", MODELS),
    ("install_plugin", PLUGINS),
    ("get_crash_reports", CRASH_REPORTS),
    ("set_crash_reports", CRASH_REPORTS),
    ("report_webview_error", CRASH_REPORTS),
    ("open_project", PATHS),
    ("save_project_as", PATHS),
    ("forget_recent_project", PATHS),
    ("list_recent_projects", PATHS),
    ("list_models_for", BASE_URL),
    ("upsert_mcp_server", STDIO_MCP),
    ("restart_mcp_server", STDIO_MCP),
    ("install_bundled_skills", BUNDLED_SKILLS),
];

/// The web's policy for the command named `name`: [`Policy::Served`] only
/// for a name in [`COMMANDS`].
pub fn policy(name: &str) -> Policy {
    if let Some((_, reason)) = OFF.iter().find(|(n, _)| *n == name) {
        return Policy::Off(reason);
    }
    if served(name).is_some() {
        Policy::Served
    } else {
        Policy::Off(NOT_CLEARED)
    }
}

/// The line of a command the web serves, or `None` for one it refuses
/// ([`policy`] gives the reason).
pub fn served(name: &str) -> Option<Served> {
    if OFF.iter().any(|(n, _)| *n == name) {
        return None;
    }
    COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, rule)| Served(*rule))
}

/// What the web requires of a command it serves, read from its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Served(Rule);

impl Served {
    /// Whether it may run while its user is over quota or the disk is past
    /// its mark: it only reads, or it frees space.
    pub fn runs_over_quota(self) -> bool {
        matches!(self.0.disk, Reads | Frees)
    }

    /// What [`crate::limits::RateLimits::admit`] charges it.
    pub fn ask(self) -> crate::limits::Ask {
        use crate::limits::{Ask, Exclusive};
        match self.0.load {
            Light => Ask::Light,
            KeyTest => Ask::KeyTest,
            Turn => Ask::Exclusive(Exclusive::Turn),
            Render => Ask::Exclusive(Exclusive::Render),
        }
    }

    /// Whether it renders, so it spends the render budget and waits in the
    /// render line.
    pub fn renders(self) -> bool {
        self.0.load == Render
    }

    /// What it does to the user's storage.
    pub fn disk(self) -> Disk {
        self.0.disk
    }

    /// The load it puts on the server.
    pub fn load(self) -> Load {
        self.0.load
    }

    /// The paths it may take.
    pub fn paths(self) -> Paths {
        self.0.paths
    }

    /// Checks and narrows its path arguments before the registry runs it;
    /// the error is the `400` text. Two served commands take a path.
    /// `batch_load` reads: every path must be a file the page uploaded into
    /// the open project (ADR 0013 §5, "staged upload paths only"), so a
    /// request cannot load another user's audio, the data root or any other
    /// server file. `render_range` writes: its path becomes a file in the
    /// open project's exports folder (see `export_only`). A new served
    /// command that takes a path gets a [`Paths`] value of its own.
    ///
    /// The check holds only while the server is the single writer of every
    /// store folder (ADR 0013 §7.4): a clip keeps the store path it loaded
    /// from, and render, playback, export and `/api/file` reopen it by name
    /// later, so a second writer that could swap a file there for a link
    /// would win after the load however this check opened it. That is why it
    /// checks paths and does not hold the file open: the guard is that no one
    /// else can write the store, and no command or tool makes a link in it.
    pub fn check_args(
        self,
        args: &mut serde_json::Value,
        project: Option<&std::path::Path>,
    ) -> Result<(), String> {
        match self.0.paths {
            NoPath => Ok(()),
            UploadedOnly => uploaded_only(args, project),
            ExportOnly => export_only(args, project),
        }
    }
}

/// Where an upload lands, under the open project: the audio store's
/// folder of imported files (`tools::tool::load::import_into_project`).
pub const UPLOADED: &str = ".audiograph/derived";

/// The folder an export is written to and downloaded from
/// (`GET /api/exports/{name}`), under the open project.
pub const EXPORTS: &str = "exports";

/// `render_range` writes `outPath`. The page's save dialog names
/// `exports/<file name>` (ADR 0013 §2, `transport.saveDialog`); that
/// spelling, and only that, is turned into the open project's exports
/// folder here, so an export cannot write anywhere else on the server.
fn export_only(
    args: &mut serde_json::Value,
    project: Option<&std::path::Path>,
) -> Result<(), String> {
    let refused = || "an export is saved as exports/<file name>".to_owned();
    let Some(project) = project else {
        return Err("open a project first".into());
    };
    // The engine refuses an empty or reversed range too, but as a failed
    // render (500); it is the request that is wrong.
    let seconds = |key: &str| args.get(key).and_then(serde_json::Value::as_f64);
    if let (Some(start), Some(end)) = (seconds("startSec"), seconds("endSec")) {
        if end <= start {
            return Err("the export's end must come after its start".into());
        }
    }
    let wanted = args
        .get("outPath")
        .and_then(|p| p.as_str())
        .ok_or_else(refused)?;
    let name = wanted
        .strip_prefix("exports/")
        .and_then(plain_name)
        .ok_or_else(refused)?;
    // The server clears files named like an export's staging file from
    // exports folders when it starts (`files::clear_export_staging`), so an
    // export saved under such a name would be deleted at the next restart.
    if tools::whole_file::is_staging_name(std::ffi::OsStr::new(name)) {
        return Err(format!(
            "{name} is a name the server keeps for exports still being written; choose another"
        ));
    }
    let folder = project.join(EXPORTS);
    // 0700 like every other folder the server makes for a user (#1341).
    crate::registry::make_private_dir(&folder)
        .map_err(|e| format!("could not make the exports folder: {e}"))?;
    // The folder itself must not lead out of the project (a link put
    // there by hand on a desktop-made project, say).
    let real = folder.canonicalize().map_err(|_| refused())?;
    let root = project.canonicalize().map_err(|_| refused())?;
    if real.parent() != Some(root.as_path()) {
        return Err(refused());
    }
    let out = real.join(name);
    if out.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err(format!("{wanted} is not a file that can be replaced"));
    }
    args["outPath"] = serde_json::Value::String(out.to_string_lossy().into_owned());
    Ok(())
}

/// `name` if it is one plain file name: no folder, no `.` or `..`, no NUL
/// or separator of either platform, at most 255 bytes.
fn plain_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0', ':']);
    ok.then_some(name)
}

/// `batch_load`'s paths: see [`Served::check_args`].
fn uploaded_only(
    args: &serde_json::Value,
    project: Option<&std::path::Path>,
) -> Result<(), String> {
    let Some(project) = project else {
        return Err("open a project first".into());
    };
    let Some(paths) = args.get("paths").and_then(|p| p.as_array()) else {
        return Err("`paths` must be a list of uploaded files".into());
    };
    // Resolved once, so links and `..` in a path are judged by where they
    // really lead, and the store's own spelling cannot differ from theirs.
    let store = project
        .join(UPLOADED)
        .canonicalize()
        .map_err(|_| "nothing has been uploaded to this project".to_owned())?;
    for path in paths {
        let not_uploaded = || format!("{path} is not a file uploaded to this project");
        let path = path.as_str().ok_or_else(not_uploaded)?;
        let given = std::path::Path::new(path);
        if !given.is_absolute() || tools::confine::spelled_as_folder(path) {
            return Err(not_uploaded());
        }
        let real = given.canonicalize().map_err(|_| not_uploaded())?;
        if real.parent() != Some(store.as_path()) || !real.is_file() {
            return Err(not_uploaded());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name on neither list is refused, not served.
    #[test]
    fn an_unlisted_command_is_refused() {
        assert_eq!(policy("a_command_nobody_cleared"), Policy::Off(NOT_CLEARED));
    }

    /// A §8 command is refused with its own reason.
    #[test]
    fn an_off_command_gives_its_reason() {
        assert_eq!(policy("install_plugin"), Policy::Off(PLUGINS));
        assert_eq!(policy("get_session_head"), Policy::Served);
    }

    /// Reads and deletes run over quota; anything that may grow the user's
    /// files does not, a read-named one that writes included (#1245).
    #[test]
    fn reads_and_deletes_run_over_quota_and_writes_do_not() {
        for ok in ["get_graph", "list_tracks", "read_skill", "delete_skill"] {
            assert!(served(ok).unwrap().runs_over_quota(), "{ok}");
        }
        for refused in [
            "send_message",
            "render_range",
            "batch_load",
            "upsert_skill",
            "get_lane_peaks",
        ] {
            assert!(!served(refused).unwrap().runs_over_quota(), "{refused}");
        }
    }

    /// Each line's load picks what the rate limits charge.
    #[test]
    fn a_commands_load_picks_its_ask() {
        use crate::limits::{Ask, Exclusive};
        let ask = |n| served(n).unwrap().ask();
        assert_eq!(ask("send_message"), Ask::Exclusive(Exclusive::Turn));
        for render in ["render_preview", "render_range", "prepare_compare"] {
            assert_eq!(ask(render), Ask::Exclusive(Exclusive::Render), "{render}");
            assert!(served(render).unwrap().renders(), "{render}");
        }
        assert_eq!(ask("test_api_key"), Ask::KeyTest);
        assert_eq!(ask("test_api_key_for"), Ask::KeyTest);
        assert_eq!(ask("get_graph"), Ask::Light);
        assert!(!served("get_graph").unwrap().renders());
    }

    /// An off or unlisted command has no line to serve.
    #[test]
    fn only_a_served_command_has_a_line() {
        assert!(served("install_plugin").is_none());
        assert!(served("a_command_nobody_cleared").is_none());
        assert_eq!(served("batch_load").unwrap().paths(), Paths::UploadedOnly);
        assert_eq!(served("render_range").unwrap().paths(), Paths::ExportOnly);
    }

    /// A/B compare is served now that its renders are metered (#1215).
    #[test]
    fn compare_is_served() {
        for name in ["prepare_compare", "end_compare", "accept_b"] {
            assert_eq!(policy(name), Policy::Served, "{name}");
        }
    }
    /// The exports folder is private like the user's other folders, whatever
    /// the process umask (#1341).
    #[cfg(unix)]
    #[test]
    fn the_exports_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let project = tempfile::tempdir().unwrap();
        let mut args = serde_json::json!({ "outPath": "exports/mix.wav" });
        export_only(&mut args, Some(project.path())).unwrap();
        let mode = std::fs::metadata(project.path().join(EXPORTS))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
