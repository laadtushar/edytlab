//! The name-to-function table of every command (ADR 0013, §2 and §9 row 1).
//!
//! The desktop reaches a command through Tauri's `generate_handler!` list; a
//! hosted server has no such list, so it looks the name up here and calls
//! [`call`] with the request's JSON. The two lists hold the same names, which
//! the desktop crate's `tests/command_registry.rs` checks, so a new command
//! cannot reach one side only.
//!
//! An entry is a [`Body::Blocking`] or [`Body::Async`] body from
//! [`crate::commands`], with the names of its arguments, or
//! [`Body::NotMoved`]: the command still
//! has its body in the desktop crate, and a server answers it
//! [`CallError::NotServed`]. Bodies move here a family at a time.
//!
//! Arguments arrive as the frontend sends them to Tauri: one JSON object whose
//! keys are the camel-cased parameter names (`nodeId` for `node_id`), with an
//! absent key read as `None` for an optional one and an unknown key ignored,
//! which is what Tauri does with a command's arguments. Only the top-level
//! keys are renamed; a nested value keeps its own type's serde names.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::commands::{
    agent, agent_profiles, diagnostics, history, import, markers, mcp_servers, memory, project,
    render, settings, skill_library, templates, tracks, transcript,
};
use crate::error::CommandError;
use crate::host::Host;
use crate::state::Workspace;

/// A blocking command body behind the registry: it takes the workspace, the
/// host and the request's JSON arguments, and answers with the JSON result.
pub type BlockingFn = fn(&Workspace, &dyn Host, Value) -> Result<Value, CallError>;

/// An async command body behind the registry: it owns the workspace, the host
/// and the request's JSON arguments, and its future answers with the JSON
/// result.
pub type AsyncFn = fn(
    Workspace,
    Arc<dyn Host>,
    Value,
) -> Pin<Box<dyn Future<Output = Result<Value, CallError>> + Send>>;

/// How a command is run.
#[derive(Clone, Copy)]
pub enum Body {
    /// Runs on Tokio's blocking pool: like every session command it may wait
    /// on a lock a running tool holds (#421, #498).
    Blocking(BlockingFn),
    /// Runs as a task of its own on the runtime: a body that awaits across
    /// its work (a chat turn holds the agent's lock across the model's
    /// replies) and puts any lock wait on the blocking pool itself.
    Async(AsyncFn),
    /// Its body is still in the desktop crate.
    NotMoved,
}

/// One command: its name as the frontend invokes it, the names of its
/// arguments as the body takes them (snake case, in order; empty for a
/// [`Body::NotMoved`] command), and its body.
#[derive(Clone, Copy)]
pub struct Command {
    /// The name the frontend invokes, as in `generate_handler!`.
    pub name: &'static str,
    /// The body's argument names, snake case, in order.
    pub args: &'static [&'static str],
    /// How it runs.
    pub body: Body,
}

/// Why a call through the registry did not answer with a result. Each kind is
/// its own HTTP status on the web (§2).
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// No command has this name.
    #[error("unknown command: {0}")]
    Unknown(String),
    /// The command exists but is not served through the registry; the text
    /// says why.
    #[error("{0}")]
    NotServed(&'static str),
    /// The arguments are not what the command takes.
    #[error("invalid arguments: {0}")]
    BadArgs(String),
    /// The command ran and failed, with the error the desktop answers.
    #[error(transparent)]
    Failed(#[from] CommandError),
    /// The command's result would not serialise: a bug in a result type.
    #[error("could not encode the result: {0}")]
    BadReply(String),
}

/// What a server answers for a command whose body has not moved here yet.
pub const NOT_MOVED: &str = "this command is not served here yet";

/// The command named `name`, if there is one.
pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// Every command, in the order of the desktop's `generate_handler!` list.
pub fn commands() -> &'static [Command] {
    COMMANDS
}

/// Runs the command named `name` with `args` (the JSON object the frontend
/// sends; `null` for none) on `ws`, sending its events through `host`.
///
/// A blocking body runs on Tokio's blocking pool and an async one as a task of
/// its own, so this must be awaited inside a Tokio runtime. Either way the
/// body runs to its end even if the caller stops waiting, as a desktop command
/// does. A panic in the body comes back as [`CommandError::TaskFailed`], as
/// the desktop's `blocking` helper answers.
pub async fn call(
    name: &str,
    ws: Workspace,
    host: Arc<dyn Host>,
    args: Value,
) -> Result<Value, CallError> {
    let command = find(name).ok_or_else(|| CallError::Unknown(name.to_owned()))?;
    match command.body {
        Body::NotMoved => Err(CallError::NotServed(NOT_MOVED)),
        Body::Blocking(body) => tokio::task::spawn_blocking(move || run(body, &ws, &*host, args))
            .await
            .map_err(|e| CallError::Failed(CommandError::TaskFailed(e.to_string())))?,
        Body::Async(body) => tokio::spawn(body(ws, host, args))
            .await
            .map_err(|e| CallError::Failed(CommandError::TaskFailed(e.to_string())))?,
    }
}

/// Runs a blocking body on the calling thread. A body that runs a tool or
/// rebuilds history with a dispatcher of its own (`rederive`) does so under
/// the workspace's path guard, if it has one (the web server's,
/// [`Workspace::confine_tools`], ADR 0013 §7). An async body has no one
/// thread for that scope: the tools a chat turn calls go through the
/// workspace's dispatcher, which carries the guard itself, and the work it
/// puts on the blocking pool runs under the scope there
/// (`commands::agent`'s `blocking`). A render the body makes is counted by
/// the workspace's render meter the same way, if it has one (#1215).
fn run(body: BlockingFn, ws: &Workspace, host: &dyn Host, args: Value) -> Result<Value, CallError> {
    ws.in_command_scope(|| body(ws, host, args))
}

/// Reads a command's arguments; `null` is no arguments.
fn parse<T: DeserializeOwned>(args: Value) -> Result<T, CallError> {
    let args = if args.is_null() {
        Value::Object(serde_json::Map::default())
    } else {
        args
    };
    serde_json::from_value(args).map_err(|e| CallError::BadArgs(e.to_string()))
}

/// Encodes a command's result; `()` is `null`, as Tauri answers it.
fn reply<T: Serialize>(result: T) -> Result<Value, CallError> {
    serde_json::to_value(result).map_err(|e| CallError::BadReply(e.to_string()))
}

/// An entry for a body in [`crate::commands`]: `blocking!(name = family(arg:
/// Type, ..))` declares the arguments once, so the names the registry lists
/// are the names it reads.
macro_rules! blocking {
    ($name:ident = $family:ident ( $($arg:ident : $ty:ty),* $(,)? )) => {
        Command {
            name: stringify!($name),
            args: &[$(stringify!($arg)),*],
            body: Body::Blocking(|ws, host, args| {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args {
                    $($arg: $ty,)*
                }
                #[allow(unused_variables)]
                let Args { $($arg),* } = parse(args)?;
                reply($family::$name(ws, host, $($arg),*)?)
            }),
        }
    };
}

/// An entry for an async body in [`crate::commands`]: `async_body!(name =
/// family(arg: Type, ..))`, read as [`blocking!`] reads its arguments.
macro_rules! async_body {
    ($name:ident = $family:ident ( $($arg:ident : $ty:ty),* $(,)? )) => {
        Command {
            name: stringify!($name),
            args: &[$(stringify!($arg)),*],
            body: Body::Async(|ws, host, args| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Args {
                        $($arg: $ty,)*
                    }
                    #[allow(unused_variables)]
                    let Args { $($arg),* } = parse(args)?;
                    reply($family::$name(&ws, &*host, $($arg),*).await?)
                })
            }),
        }
    };
}

/// An entry for a command whose body is still in the desktop crate.
macro_rules! not_moved {
    ($name:ident) => {
        Command {
            name: stringify!($name),
            args: &[],
            body: Body::NotMoved,
        }
    };
}

static COMMANDS: &[Command] = &[
    blocking!(open_project = project(path: String)),
    blocking!(batch_load = import(paths: Vec<String>, names: Option<Vec<String>>)),
    async_body!(send_message = agent(text: String, disabled_tools: Vec<String>)),
    // Off on the web until the server can refuse a base URL (ADR 0013 §8).
    async_body!(
        save_provider_settings = settings(
            provider: String,
            key: Option<String>,
            model: Option<String>,
            base_url: Option<String>,
            effort: Option<String>
        )
    ),
    async_body!(get_base_url_for = settings(provider: String)),
    async_body!(default_base_url_for = settings(provider: String)),
    async_body!(get_effort_for = settings(provider: String)),
    async_body!(set_plan_first = agent(enabled: bool)),
    blocking!(get_plan_first = agent()),
    blocking!(reject_plan = agent()),
    async_body!(has_api_key = settings()),
    async_body!(has_api_key_for = settings(provider: String)),
    async_body!(get_keychain_persistence = settings()),
    not_moved!(ml_runtime_status),
    blocking!(third_party_notices = diagnostics()),
    not_moved!(get_crash_reports),
    not_moved!(set_crash_reports),
    not_moved!(report_webview_error),
    not_moved!(ml_model_status),
    not_moved!(download_ml_model),
    not_moved!(cancel_ml_model_download),
    not_moved!(remove_ml_model),
    async_body!(clear_api_key_for = settings(provider: String)),
    async_body!(test_api_key = settings(key: String)),
    // Off on the web until the server can refuse a base URL (ADR 0013 §8).
    async_body!(
        test_api_key_for = settings(
            provider: String,
            key: String,
            base_url: Option<String>,
            model: Option<String>
        )
    ),
    async_body!(list_providers = settings()),
    async_body!(list_models_for = settings(provider: String, api_key: Option<String>)),
    async_body!(get_active_provider = settings()),
    async_body!(get_active_model = settings(provider: String)),
    blocking!(get_session_head = history()),
    blocking!(get_node = history(id: String)),
    blocking!(get_graph = history()),
    blocking!(render_preview = render(node: String)),
    blocking!(get_render_warnings = render(node: String)),
    blocking!(render_range = render(node_id: String, start_sec: f64, end_sec: f64, out_path: String)),
    blocking!(prepare_compare = render(a: String, b: String)),
    blocking!(end_compare = render(compare_id: u64)),
    blocking!(accept_b = render(b: String)),
    blocking!(approve_plan = agent(steps: Option<Vec<agent::EditedStep>>)),
    blocking!(set_selection_context = agent(range: Option<tools::Range>)),
    blocking!(add_marker = markers(time: f64, name: String)),
    blocking!(remove_marker = markers(id: String)),
    blocking!(update_marker = markers(id: String, name: Option<String>, time: Option<f64>, start: Option<f64>, end: Option<f64>)),
    blocking!(cancel_long_running_tool = agent()),
    // Not served on the web yet: whether a hosted turn may be stopped this
    // way is a policy line in `web_server::policy` still to decide (#1454).
    // The desktop calls `commands::agent::stop_chat_turn`.
    not_moved!(stop_chat_turn),
    blocking!(list_markers = markers()),
    // The loopback media server is the desktop window's own transport (#1220).
    not_moved!(media_server_url),
    blocking!(get_transcript = transcript()),
    blocking!(cut_transcript_words = transcript(track: usize, from_word: usize, to_word: usize)),
    blocking!(list_tracks = tracks()),
    blocking!(get_lane_peaks = tracks(track: usize, per_sec: u32, start_sec: f64, end_sec: f64)),
    blocking!(set_track_gain = tracks(track: usize, gain_db: f32)),
    blocking!(set_track_pan = tracks(track: usize, pan: f32)),
    blocking!(set_track_muted = tracks(track: usize, muted: bool)),
    blocking!(rename_track = tracks(track: usize, name: String)),
    blocking!(remove_track = tracks(track: usize)),
    blocking!(duplicate_track = tracks(track: usize)),
    blocking!(get_project_meta = project()),
    blocking!(set_project_meta = project(name: String, notes: Option<String>, artist: Option<String>, album: Option<String>, year: Option<String>)),
    blocking!(get_view_state = project()),
    blocking!(save_view_state = project(view: crate::project::ViewState)),
    blocking!(get_head_trail = project()),
    blocking!(save_head_trail = project(trail: session::trail::HeadTrail)),
    blocking!(save_project_as = project(dest: String)),
    blocking!(list_recent_projects = project()),
    blocking!(forget_recent_project = project(path: String)),
    blocking!(set_track_soloed = tracks(track: usize, soloed: bool)),
    blocking!(set_sync_lock = tracks(enabled: bool)),
    blocking!(get_sync_lock = tracks()),
    blocking!(set_clip_envelope = tracks(track: usize, clip: usize, points: Vec<tracks::EnvelopePointSummary>)),
    blocking!(move_clip = tracks(track: usize, clip: usize, start_sec: f64)),
    blocking!(remove_clip = tracks(track: usize, clip: usize)),
    blocking!(set_head_to = history(node_id: String)),
    blocking!(rename_node = history(node_id: String, label: String)),
    blocking!(list_capabilities = skill_library()),
    blocking!(list_skills = skill_library()),
    blocking!(read_skill = skill_library(name: String)),
    blocking!(upsert_skill = skill_library(name: String, content: skill_library::SkillContent)),
    blocking!(delete_skill = skill_library(name: String)),
    blocking!(list_agent_profiles = agent_profiles()),
    blocking!(read_agent_profile = agent_profiles(name: String)),
    async_body!(upsert_agent_profile = agent_profiles(name: String, content: agent_profiles::AgentProfileContent)),
    async_body!(delete_agent_profile = agent_profiles(name: String)),
    blocking!(get_active_agent_profile = agent_profiles()),
    async_body!(set_active_agent_profile = agent_profiles(name: Option<String>)),
    blocking!(list_mcp_servers = mcp_servers()),
    blocking!(read_mcp_server = mcp_servers(id: String)),
    // Off on the web until the host can refuse stdio servers (ADR 0013 §8, §9 row 9).
    not_moved!(upsert_mcp_server),
    blocking!(delete_mcp_server = mcp_servers(id: String)),
    // Off on the web until the host can refuse stdio servers (ADR 0013 §8, §9 row 9).
    not_moved!(restart_mcp_server),
    not_moved!(chatgpt_status),
    not_moved!(chatgpt_sign_in),
    not_moved!(chatgpt_cancel_sign_in),
    not_moved!(chatgpt_sign_out),
    not_moved!(chatgpt_forget_registration),
    not_moved!(chatgpt_take_pending_message),
    not_moved!(open_chatgpt_usage),
    blocking!(read_memory = memory(scope: String)),
    blocking!(write_memory = memory(scope: String, contents: String)),
    blocking!(list_templates = templates()),
    blocking!(apply_template = templates(name: String)),
    not_moved!(start_recording),
    not_moved!(calibrate_recording_latency),
    not_moved!(cancel_recording_latency),
    not_moved!(get_recording_latency),
    not_moved!(set_recording_latency),
    not_moved!(punch_record),
    not_moved!(cancel_punch_record),
    not_moved!(timer_record),
    not_moved!(cancel_timer_record),
    not_moved!(stop_recording),
    not_moved!(interrupted_takes),
    not_moved!(resolve_interrupted_take),
    not_moved!(install_bundled_skills),
    not_moved!(install_plugin),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;
    use crate::host::test_support::CollectingHost;

    #[test]
    fn a_body_runs_under_the_workspaces_path_guard_and_only_then() {
        fn in_scope(_: &Workspace, _: &dyn Host, _: Value) -> Result<Value, CallError> {
            Ok(Value::Bool(tools::confine::current().is_some()))
        }
        let host = CollectingHost::default();
        let plain = Workspace::new();
        assert_eq!(
            run(in_scope, &plain, &host, Value::Null).unwrap(),
            json!(false)
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let web = Workspace::new();
        web.confine_tools(dir.path(), &[]).expect("confine");
        assert_eq!(
            run(in_scope, &web, &host, Value::Null).unwrap(),
            json!(true)
        );
        assert!(
            tools::confine::current().is_none(),
            "the scope ends with the body"
        );
    }

    /// A project whose head is one empty ten-second node, opened.
    fn opened() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut store = session::Store::open(dir.path()).expect("store");
            store
                .append(session::SessionNode {
                    id: session::NodeId([0u8; 32]),
                    parent: None,
                    created_at: chrono::Utc::now(),
                    label: Some("start".into()),
                    reasoning: None,
                    state: session::SessionState {
                        tracks: Vec::new(),
                        bus_routing: session::BusGraph::default(),
                        master_chain: Vec::new(),
                        tempo_map: session::TempoMap::default(),
                        key_map: None,
                        transcript: None,
                        sample_rate: 48_000,
                        length_samples: 480_000,
                        annotations: Vec::new(),
                        sync_lock: false,
                    },
                    op: None,
                })
                .expect("append");
        }
        let ws = Workspace::new();
        crate::open_project::open_project_with(&ws, dir.path().to_path_buf(), |_, _| {})
            .expect("open");
        (dir, ws)
    }

    #[test]
    fn every_name_is_listed_once() {
        let mut seen = BTreeSet::new();
        for c in commands() {
            assert!(seen.insert(c.name), "`{}` is listed twice", c.name);
        }
    }

    #[tokio::test]
    async fn an_unknown_name_is_unknown() {
        let err = call(
            "no_such_command",
            Workspace::new(),
            Arc::new(CollectingHost::default()),
            Value::Null,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, CallError::Unknown(ref n) if n == "no_such_command"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_command_whose_body_has_not_moved_is_not_served() {
        assert!(matches!(
            find("get_crash_reports").map(|c| c.body),
            Some(Body::NotMoved)
        ));
        let err = call(
            "get_crash_reports",
            Workspace::new(),
            Arc::new(CollectingHost::default()),
            json!({}),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CallError::NotServed(NOT_MOVED)), "{err:?}");
    }

    /// A missing required argument and a wrong type are the caller's
    /// mistake, told apart from a command that ran and failed.
    #[tokio::test]
    async fn arguments_that_do_not_fit_are_bad_arguments() {
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        for args in [
            json!({}),
            json!({"time": "soon", "name": "x"}),
            json!([1, 2]),
        ] {
            let err = call(
                "add_marker",
                Workspace::new(),
                Arc::clone(&host),
                args.clone(),
            )
            .await
            .unwrap_err();
            assert!(matches!(err, CallError::BadArgs(_)), "{args}: {err:?}");
        }
    }

    /// An async body runs through the same call: a turn with no agent answers
    /// the desktop's "no agent" error, and the plan gate's commands take their
    /// camel-cased and optional arguments as Tauri does.
    #[tokio::test]
    async fn an_async_body_answers_through_call() {
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let ws = Workspace::new();
        let err = call(
            "send_message",
            ws.clone(),
            Arc::clone(&host),
            json!({"text": "hi", "disabledTools": []}),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(find("send_message").map(|c| c.body), Some(Body::Async(_))),
            "send_message is not an async body"
        );
        assert_eq!(
            err.to_string(),
            crate::error::no_agent_error(&ws).to_string()
        );
        assert_eq!(
            call("get_plan_first", ws.clone(), Arc::clone(&host), Value::Null)
                .await
                .unwrap(),
            json!(false)
        );
        call("approve_plan", ws.clone(), Arc::clone(&host), json!({}))
            .await
            .expect("an absent optional is None");
        call(
            "set_selection_context",
            ws.clone(),
            Arc::clone(&host),
            json!({"range": {"start_sec": 1.0, "end_sec": 2.0}}),
        )
        .await
        .expect("set_selection_context");
        assert!(ws.selection_snapshot().is_some());
    }

    /// The body's own error comes back as the desktop's: no project is open.
    #[tokio::test]
    async fn a_body_that_fails_answers_its_command_error() {
        let err = call(
            "get_session_head",
            Workspace::new(),
            Arc::new(CollectingHost::default()),
            Value::Null,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, CallError::Failed(CommandError::NoSession)),
            "{err:?}"
        );
        assert_eq!(err.to_string(), CommandError::NoSession.to_string());
    }

    /// Through the registry, a label is written, its event is sent through
    /// the host the call was given, and the listing and the graph see it;
    /// `nodeId` reaches `node_id` and an absent optional is `None`, as Tauri
    /// reads them.
    #[tokio::test]
    async fn a_marker_added_through_the_registry_is_listed_and_announced() {
        let (_dir, ws) = opened();
        let host = Arc::new(CollectingHost::default());
        let as_host = || -> Arc<dyn Host> { Arc::clone(&host) as Arc<dyn Host> };

        let head = call(
            "add_marker",
            ws.clone(),
            as_host(),
            json!({"time": 1.5, "name": "verse"}),
        )
        .await
        .expect("add_marker");
        let head = head.as_str().expect("head is a string").to_owned();
        assert_eq!(
            host.events(),
            vec![(markers::MARKER_CHANGED.to_owned(), Value::Null)]
        );

        let listed = call("list_markers", ws.clone(), as_host(), Value::Null)
            .await
            .expect("list");
        let listed = listed.as_array().expect("an array");
        assert_eq!(listed.len(), 1, "{listed:?}");
        let id = listed[0]["id"].as_str().expect("id").to_owned();

        let moved = call(
            "update_marker",
            ws.clone(),
            as_host(),
            json!({"id": id, "name": "chorus", "unknownKey": true}),
        )
        .await
        .expect("update_marker");
        assert_ne!(moved, json!(head));

        let graph = call("get_graph", ws.clone(), as_host(), json!({}))
            .await
            .expect("graph");
        assert_eq!(graph["head"], moved);

        let renamed = call(
            "rename_node",
            ws.clone(),
            as_host(),
            json!({"nodeId": head, "label": "first label"}),
        )
        .await
        .expect("rename_node");
        assert_eq!(renamed, Value::Null, "a unit result is null");

        let back = call(
            "set_head_to",
            ws.clone(),
            as_host(),
            json!({"nodeId": head}),
        )
        .await
        .expect("set_head_to");
        assert_eq!(back, json!(head));
        assert_eq!(
            call("get_session_head", ws, as_host(), Value::Null)
                .await
                .expect("head"),
            json!(head)
        );
    }
}
