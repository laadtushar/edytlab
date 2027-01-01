//! A timed recording has a Cancel of its own (#1455): neither it nor the
//! long-running tools' Cancel reaches the other.
//!
//! The timer here only counts down, so no microphone is opened. Gated off
//! Windows for the reason `commands_mock.rs` gives.

#![cfg(not(target_os = "windows"))]

use std::sync::Arc;
use std::time::Duration;

use edytlab_desktop_lib::commands::{self, RecorderState};
use edytlab_desktop_lib::state::Workspace;
use serde_json::json;

#[macro_use]
mod support;
use support::call;

#[test]
fn a_timed_take_and_a_running_tool_are_cancelled_apart() {
    let workspace = Workspace::new();
    // As `lib.rs` wires the window: one flag for the tools and for anything
    // reporting outside a tool call.
    let tools_flag = Arc::clone(&workspace.progress);
    assert!(tools::progress::set_process_progress(Arc::clone(
        &tools_flag
    )));

    let (app, webview) = mock_window!(
        workspace;
        commands::timer_record,
        commands::cancel_timer_record,
        commands::cancel_long_running_tool,
    );
    tauri::Manager::manage(&app, RecorderState(std::sync::Mutex::new(None)));

    // A Cancel pressed for a batch, which the batch has not read yet.
    call(&webview, "cancel_long_running_tool", json!({})).expect("cancel the tool");

    let timer = {
        let webview = webview.clone();
        std::thread::spawn(move || {
            call(
                &webview,
                "timer_record",
                json!({ "startAfterSec": 60.0, "durationSec": 1.0 }),
            )
        })
    };
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        tools_flag.cancelled(),
        "arming a timer cleared a Cancel meant for a tool"
    );
    call(&webview, "cancel_long_running_tool", json!({})).expect("cancel the tool");
    std::thread::sleep(Duration::from_millis(800));
    assert!(!timer.is_finished(), "a tool's Cancel stopped the timer");

    call(&webview, "cancel_timer_record", json!({})).expect("cancel the timer");
    let out = timer.join().expect("join").expect("timer_record");
    assert_eq!(out["cancelled"], true);
    assert_eq!(out["recorded"], false);
}
