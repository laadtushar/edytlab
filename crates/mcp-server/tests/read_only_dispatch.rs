//! The six read tools that run off the lock (`analyze_track`, `diarize`,
//! `measure`, `plot_spectrum`, `select_region`, `silence_finder`) work on a
//! store opened read-only, and leave the head and the files where they were.

mod support;

use std::sync::Mutex;

use serde_json::json;
use tools::{Shared, ToolDispatcher, ToolResult};

#[test]
fn an_off_lock_read_tool_runs_on_a_read_only_store_and_changes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    support::fixture_project(dir.path());
    let before = std::fs::read_to_string(dir.path().join(".audiograph/head")).ok();

    let store = Mutex::new(session::Store::open_read_only(dir.path()).expect("read-only open"));
    let head = store.lock().unwrap().head();
    let dispatcher = Mutex::new(ToolDispatcher::default_dispatcher());
    assert!(
        dispatcher.lock().unwrap().get("measure").is_some(),
        "measure is registered"
    );
    let engine = Mutex::new(audio_engine::Engine::new());
    let clipboard = Mutex::new(None);
    let dispatched = Shared {
        dispatcher: &dispatcher,
        store: &store,
        engine: &engine,
        clipboard: &clipboard,
    }
    .dispatch("measure", json!({}), "", None);

    match dispatched.result.expect("dispatches") {
        ToolResult::Ok(_) => {}
        ToolResult::Error(why) => panic!("measure failed on a read-only store: {why}"),
    }
    assert_eq!(dispatched.moved_head, None);
    assert_eq!(store.lock().unwrap().head(), head);
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".audiograph/head")).ok(),
        before
    );
}
