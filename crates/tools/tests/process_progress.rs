//! The process's `Progress` (ADR 0013 §9): a program with one workspace
//! makes that workspace's `Progress` the one the free functions use outside
//! a tool call, so its timed recording and its cancel command reach the same
//! sink and flag as its tools. Its own test binary, because the process's
//! `Progress` can be set once per process.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tools::progress::{self, Progress};

#[test]
fn the_workspaces_progress_becomes_the_processs() {
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let into = Arc::clone(&seen);
    let workspace = Progress::new(move |e| into.lock().unwrap().push(e));
    assert!(progress::set_process_progress(Arc::clone(&workspace)));
    assert!(
        !progress::set_process_progress(Progress::unwired()),
        "a second process Progress replaced the first"
    );

    // A job outside any tool call (no scope) reports to the workspace.
    progress::begin();
    progress::report(json!({ "kind": "timer_record", "remaining_sec": 3 }));
    assert_eq!(
        *seen.lock().unwrap(),
        [json!({ "kind": "timer_record", "remaining_sec": 3 })]
    );

    // The cancel command names the workspace; the job sees it through the
    // free function, and the next run's `begin` clears it.
    workspace.request_cancel();
    assert!(progress::cancelled());
    progress::begin();
    assert!(!workspace.cancelled());

    // `set_sink` on the process is the workspace's sink, already taken.
    assert!(!progress::set_sink(|_| {}));
}
