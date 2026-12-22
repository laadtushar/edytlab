//! A server's track ceiling (`--max-track-minutes`, `tools::output_size`)
//! holds for the agent's tools as the web runs them: through a user's own
//! confined dispatcher. The ceiling is process-wide, so this file is its own
//! test binary.

use std::path::Path;

use serde_json::{json, Value};
use tools::{ToolContext, ToolResult};
use web_server::registry::{DataRoot, Limits};
use web_server::WorkspaceRegistry;

/// A one-second silent mono 8 kHz WAV.
fn write_wav(path: &Path) {
    let data: u32 = 16_000;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [8_000u32, 16_000] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [2u16, 16] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(44 + data as usize, 0);
    std::fs::write(path, b).unwrap();
}

/// Runs `tool` with `args` in `user`'s project at `dir`, as the agent would.
fn run(reg: &WorkspaceRegistry, user: &str, dir: &Path, tool: &str, args: Value) -> ToolResult {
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
    dispatcher.invoke(tool, args, &mut ctx).expect("admitted")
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
    write_wav(&dir.join("in.wav"));
    let path = dir.join("in.wav").to_string_lossy().into_owned();
    assert!(matches!(
        run(&reg, "dana", &dir, "load", json!({ "path": path })),
        ToolResult::Ok(_)
    ));

    // An hour of silence, which the security review ran through this path.
    match run(
        &reg,
        "dana",
        &dir,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":3600.0}),
    ) {
        ToolResult::Error(m) => assert!(
            m.contains("the longest this editor makes is 1 min 0 s"),
            "{m}"
        ),
        ToolResult::Ok(v) => panic!("an hour past a one-minute ceiling was allowed: {v}"),
    }
    // One second of audio plus 59 s of silence is exactly the ceiling.
    match run(
        &reg,
        "dana",
        &dir,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":59.0}),
    ) {
        ToolResult::Ok(_) => {}
        ToolResult::Error(m) => panic!("the edge was refused: {m}"),
    }
}
