//! A web user's workspace (ADR 0013 §7): `Workspace::confine_tools` leaves
//! the agent only the web's tools and only that user's files.
//!
//! Owner-approved guard. A tool with a file or folder argument reaches the web only once the
//! argument is in one of `tools::confine`'s tables, so the guard resolves it; a tool that
//! takes paths the guard cannot see (`batch_apply`, `apply_recipe`) is not registered.

use std::collections::BTreeSet;
use std::path::Path;

use app_core::state::Workspace;
use serde_json::{json, Value};
use tools::confine::{READ_PATH_ARGS, WRITE_DIR_ARGS, WRITE_PATH_ARGS};
use tools::{ToolContext, ToolResult};

/// A one-second silent mono 8 kHz WAV.
fn write_wav(path: &Path) {
    let frames: u32 = 8_000;
    let data = frames * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&8_000u32.to_le_bytes());
    b.extend_from_slice(&16_000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(44 + data as usize, 0);
    std::fs::write(path, b).unwrap();
}

fn confined(user_dir: &Path) -> Workspace {
    let ws = Workspace::new();
    ws.confine_tools(user_dir, &["uploads"]).expect("confine");
    ws
}

#[test]
fn the_web_registers_exactly_its_tools() {
    let dir = tempfile::tempdir().unwrap();
    let ws = confined(dir.path());
    let have: BTreeSet<String> = ws.all_tool_names().into_iter().collect();
    let want: BTreeSet<String> = tools::tiers::web().iter().map(|s| s.to_string()).collect();
    assert_eq!(have, want);
    for off in ["batch_apply", "apply_recipe"] {
        assert!(!have.contains(off), "{off} is off on the web");
    }
    assert!(have.contains("transcribe"));
}

/// Every string argument whose name says it is a path, at any depth of the
/// schema (inside an array's items or an object's properties too).
fn pathy(tool: &str, schema: &Value, at: &str, found: &mut BTreeSet<(String, String)>) {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        if let Some(items) = schema.get("items") {
            pathy(tool, items, at, found);
        }
        return;
    };
    for (name, def) in props {
        let spelled = if at.is_empty() {
            name.clone()
        } else {
            format!("{at}.{name}")
        };
        let lower = name.to_lowercase();
        let is_string = def.get("type") == Some(&json!("string"))
            || def.get("items").and_then(|i| i.get("type")) == Some(&json!("string"));
        let looks = ["path", "file", "dir", "folder", "source", "dest", "url"]
            .iter()
            .any(|p| lower.contains(p));
        if is_string && looks {
            found.insert((tool.to_string(), spelled.clone()));
        }
        pathy(tool, def, &spelled, found);
    }
}

#[test]
fn every_path_argument_the_web_serves_is_resolved_by_the_guard() {
    let dir = tempfile::tempdir().unwrap();
    let ws = confined(dir.path());
    let dispatcher = ws.dispatcher.lock().unwrap();
    let mut found = BTreeSet::new();
    for name in dispatcher.tool_names() {
        let schema = dispatcher.get(&name).unwrap().schema();
        pathy(&name, &schema["input_schema"], "", &mut found);
    }
    // Text, not a path: the audio file name a CUE sheet mentions; nothing
    // is opened.
    found.remove(&("export_labels".to_string(), "file_name".to_string()));
    let table: BTreeSet<(String, String)> = READ_PATH_ARGS
        .iter()
        .chain(WRITE_PATH_ARGS.iter())
        .chain(WRITE_DIR_ARGS.iter())
        .map(|(t, a)| (t.to_string(), a.to_string()))
        .collect();
    assert_eq!(found, table);
}

#[test]
fn the_workspaces_agent_cannot_reach_another_users_files() {
    let data = tempfile::tempdir().unwrap();
    let alice = data.path().join("u/alice");
    let project = alice.join("p/proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(data.path().join("u/bob/p/proj")).unwrap();
    let bobs = data.path().join("u/bob/p/proj/secret.wav");
    write_wav(&bobs);
    write_wav(&project.join("take.wav"));

    let ws = confined(&alice);
    let mut store = session::Store::open(&project).unwrap();
    let mut clipboard = None;
    let dispatcher = ws.dispatcher.lock().unwrap();
    let mut call = |tool: &str, args: Value| {
        let mut ctx = ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        dispatcher.invoke(tool, args, &mut ctx).unwrap()
    };

    assert!(matches!(
        call("load", json!({ "path": bobs.to_string_lossy() })),
        ToolResult::Error(_)
    ));
    assert!(matches!(
        call("load", json!({ "path": "take.wav" })),
        ToolResult::Ok(_)
    ));
    let head = store_head(&project);
    let out = data.path().join("u/bob/p/proj/out.wav");
    assert!(matches!(
        call(
            "render_final",
            json!({ "node_id": head, "format": "wav", "out_path": out.to_string_lossy() })
        ),
        ToolResult::Error(_)
    ));
    assert!(!out.exists());
    assert!(matches!(
        call(
            "render_final",
            json!({ "node_id": head, "format": "wav", "out_path": "exports/mix.wav" })
        ),
        ToolResult::Ok(_)
    ));
    assert!(project.join("exports/mix.wav").is_file());
}

#[test]
fn a_chat_turns_tool_calls_are_held_to_the_users_folder() {
    // A chat turn (an async body) calls tools through `tools::Shared` on the
    // workspace's own dispatcher, off the registry's guard scope: the guard
    // the dispatcher carries is what refuses.
    let data = tempfile::tempdir().unwrap();
    let alice = data.path().join("u/alice");
    let project = alice.join("p/proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(data.path().join("u/bob/p/proj")).unwrap();
    let bobs = data.path().join("u/bob/p/proj/secret.wav");
    write_wav(&bobs);
    write_wav(&project.join("take.wav"));

    let ws = confined(&alice);
    let store = std::sync::Mutex::new(session::Store::open(&project).unwrap());
    let clipboard = std::sync::Mutex::new(None);
    let shared = tools::Shared {
        dispatcher: &ws.dispatcher,
        store: &store,
        clipboard: &clipboard,
    };
    let call = |args: Value| shared.dispatch("load", args, "", None).result.unwrap();

    match call(json!({ "path": bobs.to_string_lossy() })) {
        ToolResult::Error(why) => assert!(why.contains("outside"), "{why}"),
        ToolResult::Ok(v) => panic!("loaded another user's file: {v}"),
    }
    match call(json!({ "path": "../../../bob/p/proj/secret.wav" })) {
        ToolResult::Error(_) => {}
        ToolResult::Ok(v) => panic!("climbed out: {v}"),
    }
    assert!(matches!(
        call(json!({ "path": "take.wav" })),
        ToolResult::Ok(_)
    ));
}

/// The head of the project at `dir`, read from disk.
fn store_head(dir: &Path) -> String {
    session::Store::open_read_only(dir)
        .unwrap()
        .head()
        .expect("a head")
        .to_hex()
}

#[test]
fn a_missing_user_folder_is_an_error_not_an_unconfined_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new();
    assert!(ws.confine_tools(&dir.path().join("nope"), &[]).is_err());
    assert!(ws.dispatcher.lock().unwrap().guard().is_none());
}
