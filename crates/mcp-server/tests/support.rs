//! A fixture project shared by the end-to-end tests.

use std::path::Path;
use std::sync::Mutex;

use serde_json::json;
use tools::{Shared, ToolDispatcher, ToolResult};

/// A project folder with one 1 s, 440 Hz track ("tone"), built through the
/// registry the way the window's agent would. The store is dropped before
/// this returns, so the server opens a folder nobody else holds.
pub fn fixture_project(dir: &Path) {
    let store = Mutex::new(session::Store::open(dir).expect("open fixture store"));
    let dispatcher = Mutex::new(ToolDispatcher::default_dispatcher());
    let engine = Mutex::new(audio_engine::Engine::new());
    let clipboard = Mutex::new(None);
    let made = Shared {
        dispatcher: &dispatcher,
        store: &store,
        engine: &engine,
        clipboard: &clipboard,
    }
    .dispatch(
        "generate_tone",
        json!({ "frequency_hz": 440.0, "duration_sec": 1.0, "amplitude": 0.5 }),
        "",
        None,
    );
    match made.result.expect("generate_tone dispatches") {
        ToolResult::Ok(_) => {}
        ToolResult::Error(why) => panic!("the fixture tone failed: {why}"),
    }
}
