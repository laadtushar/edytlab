//! A server's track ceiling (`--max-track-minutes`, `tools::output_size`)
//! holds for the agent's tools as the web runs them: through a user's own
//! confined dispatcher. The ceiling is process-wide, so this file is its own
//! test binary.

mod support;

use std::path::Path;

use serde_json::{json, Value};
use tools::{ToolContext, ToolResult};
use web_server::registry::{DataRoot, Limits};
use web_server::WorkspaceRegistry;

/// Runs `tool` with `args` in `user`'s project at `dir`, as the agent would;
/// also whether the project's history moved.
fn run(
    reg: &WorkspaceRegistry,
    user: &str,
    dir: &Path,
    tool: &str,
    args: Value,
) -> (ToolResult, bool) {
    let lease = reg
        .open(user, dir, |ws| {
            app_core::open_project::open_project_with(ws, dir.to_path_buf(), |_, _| {}).map(drop)
        })
        .expect("room")
        .expect("opened");
    let ws = lease.workspace();
    let store = ws.store_handle().expect("a project is open");
    let mut store = store.lock().unwrap();
    let dispatcher = ws.dispatcher.lock().unwrap();
    let mut clipboard = None;
    let mut ctx = ToolContext {
        store: &mut store,
        user_message: "",
        clipboard: &mut clipboard,
        allowed_tools: None,
    };
    let before = ctx.store.head();
    let result = dispatcher.invoke(tool, args, &mut ctx).expect("admitted");
    let moved = ctx.store.head() != before;
    (result, moved)
}

#[test]
fn an_edit_past_the_servers_ceiling_is_refused_and_one_at_it_is_not() {
    tools::output_size::configure(60.0);
    let root = tempfile::tempdir().unwrap();
    let reg = WorkspaceRegistry::new(
        Limits {
            max_workspaces_per_process: 4,
            ..Limits::default()
        },
        Some(DataRoot::new(root.path())),
    );
    let dir = root.path().join("u/dana/p/talk");
    std::fs::create_dir_all(&dir).unwrap();
    support::write_wav(&dir.join("in.wav"));
    let path = dir.join("in.wav").to_string_lossy().into_owned();
    assert!(matches!(
        run(&reg, "dana", &dir, "load", json!({ "path": path })),
        (ToolResult::Ok(_), true)
    ));

    // An hour of silence, which the security review ran through this path.
    match run(
        &reg,
        "dana",
        &dir,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":3600.0}),
    ) {
        (ToolResult::Error(m), moved) => {
            assert!(
                m.contains("the longest this editor makes is 1 min 0 s"),
                "{m}"
            );
            assert!(!moved, "the refused edit added nothing to the history");
        }
        (ToolResult::Ok(v), _) => panic!("an hour past a one-minute ceiling was allowed: {v}"),
    }
    // One second of audio plus 59 s of silence is exactly the ceiling.
    match run(
        &reg,
        "dana",
        &dir,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":59.0}),
    ) {
        (ToolResult::Ok(_), moved) => assert!(moved, "the edit at the edge was made"),
        (ToolResult::Error(m), _) => panic!("the edge was refused: {m}"),
    }
}
