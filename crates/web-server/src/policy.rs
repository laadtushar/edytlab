//! Which commands the web serves (ADR 0013 §8). Refuses by default.
//!
//! A command reaches the web only once someone has decided it is safe
//! there: its name is in [`SERVED`]. Every other command answers `501` with a
//! reason before the registry runs it, so a family that moves into the
//! registry stays refused until its names are added here. [`OFF`] holds the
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
const AGENT: &str =
    "the agent waits for its file confinement and the server's key store (#1191, #1185)";
const NOT_REVIEWED: &str = "this command has not been reviewed for the web yet";

/// The commands the web runs. A name joins this list in the PR that moves
/// its body into the registry, and only if §8 counts it "served as it is".
pub const SERVED: &[&str] = &[
    // history
    "get_session_head",
    "get_node",
    "get_graph",
    "set_head_to",
    "rename_node",
    // markers
    "add_marker",
    "remove_marker",
    "update_marker",
    "list_markers",
    // skills: the user's own skill library, kept per user (ADR 0013 §8)
    "list_skills",
    "read_skill",
    "upsert_skill",
    "delete_skill",
    "list_capabilities",
    // tracks and clips: edits by track and clip index inside the open
    // project, no path argument
    "list_tracks",
    "set_track_gain",
    "set_track_pan",
    "set_track_muted",
    "set_track_soloed",
    "rename_track",
    "remove_track",
    "duplicate_track",
    "set_sync_lock",
    "get_sync_lock",
    "set_clip_envelope",
    "move_clip",
    "remove_clip",
    // transcript: track and word indexes only; a cut runs through the
    // dispatcher, which is confined to the user's projects (#1191)
    "get_transcript",
    "cut_transcript_words",
    // project details, view and head trail: the open project's own
    // metadata files, no path argument; set_project_meta bounds what it keeps
    "get_project_meta",
    "set_project_meta",
    "get_view_state",
    "save_view_state",
    "get_head_trail",
    "save_head_trail",
    // MCP servers: the user's own registration file, kept per user. Adding
    // or restarting one stays off (`STDIO_MCP`); listing, reading and
    // removing an entry start nothing.
    "list_mcp_servers",
    "read_mcp_server",
    "delete_mcp_server",
    // Memory: the agent's notes, one file per fixed scope in the user's own
    // config folder. The scope is a name from a fixed list, never a path.
    "read_memory",
    "write_memory",
    // Provider settings: the user's own keys and choices, sealed per user
    // (#1185). Saving and testing take a provider at its own address only:
    // the server's workspaces refuse a base URL, Ollama and the ChatGPT
    // plan (`AgentSettings::offer_fixed_hosts_only`), and neither repeats
    // the key. Listing a provider's models stays off (`BASE_URL`).
    "save_provider_settings",
    "test_api_key_for",
    "get_base_url_for",
    "default_base_url_for",
    "get_effort_for",
    "has_api_key",
    "has_api_key_for",
    "get_keychain_persistence",
    "clear_api_key_for",
    "test_api_key",
    "list_providers",
    "get_active_provider",
    "get_active_model",
    // Agent profiles: one file per name in the user's own config folder. A
    // name is 1-64 ASCII letters, digits, `-` or `_` (`agent_profile_path`).
    "list_agent_profiles",
    "read_agent_profile",
    "upsert_agent_profile",
    "delete_agent_profile",
    "get_active_agent_profile",
    "set_active_agent_profile",
    // The operator's read-only resources folder (`--resources-dir`): templates
    // are found by the name inside each file, never by a path the page sends.
    "list_templates",
    "apply_template",
    "third_party_notices",
    // import: only files already uploaded into the open project; see
    // [`check_args`].
    "batch_load",
];

/// The §8 commands the web refuses, each with its reason. The commands that take
/// a path and the one that reads a base URL are restricted rather than off in §8;
/// they stay here until their argument checks are built.
pub const OFF: &[(&str, &str)] = &[
    ("start_recording", RECORDING),
    ("stop_recording", RECORDING),
    ("timer_record", RECORDING),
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
    ("render_range", PATHS),
    ("list_models_for", BASE_URL),
    ("upsert_mcp_server", STDIO_MCP),
    ("restart_mcp_server", STDIO_MCP),
    ("install_bundled_skills", BUNDLED_SKILLS),
    ("send_message", AGENT),
    ("set_plan_first", AGENT),
    ("get_plan_first", AGENT),
    ("reject_plan", AGENT),
    ("approve_plan", AGENT),
    ("set_selection_context", AGENT),
    ("cancel_long_running_tool", AGENT),
    // Moved by #1207 after this list was written; off until the security
    // review has looked at what it reads on the web.
    ("get_lane_peaks", NOT_REVIEWED),
];

/// The web's policy for the command named `name`: [`Policy::Served`] only
/// for a name in [`SERVED`].
pub fn policy(name: &str) -> Policy {
    if let Some((_, reason)) = OFF.iter().find(|(n, _)| *n == name) {
        return Policy::Off(reason);
    }
    if SERVED.contains(&name) {
        Policy::Served
    } else {
        Policy::Off(NOT_CLEARED)
    }
}

/// Where an upload lands, under the open project: the audio store's
/// folder of imported files (`tools::tool::load::import_into_project`).
pub const UPLOADED: &str = ".audiograph/derived";

/// Why the web refuses a served command's arguments (`400` with this text),
/// checked before the registry runs it. Only `batch_load` takes paths among
/// the served commands: every path must be a file the page uploaded into
/// the open project (ADR 0013 §5, "staged upload paths only"), so a request
/// cannot load another user's audio, the data root or any other server file.
///
/// The check holds only while the server is the single writer of every
/// store folder (ADR 0013 §7.4): a clip keeps the store path it loaded
/// from, and render, playback, export and `/api/file` reopen it by name
/// later, so a second writer that could swap a file there for a link would
/// win after the load however this check opened it. That is why it checks
/// paths and does not hold the file open: the guard is that no one else
/// can write the store, and no command or tool makes a link in it.
pub fn check_args(
    name: &str,
    args: &serde_json::Value,
    project: Option<&std::path::Path>,
) -> Result<(), String> {
    if name != "batch_load" {
        return Ok(());
    }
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
}
