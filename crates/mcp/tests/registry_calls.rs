//! How a tool call through the registry behaves while it waits (#1461):
//! a wait of up to two minutes must not hold up the rest of the registry,
//! and both the chat's Stop and stopping the server must end it.
//!
//! Real `sh` servers, as in `stdio_transport.rs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use mcp::{McpRegistry, McpServerConfig, McpServerStatus};

/// Answers the handshake and lists one tool, `wedged`, which it never
/// answers.
const NEVER_ANSWERS: &str = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"never-answers"}}}\n' ;;
    *'"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"wedged","inputSchema":{"type":"object"}}]}}\n' ;;
  esac
done
"#;

fn config() -> McpServerConfig {
    McpServerConfig::Stdio {
        command: "sh".into(),
        args: vec!["-c".into(), NEVER_ANSWERS.into()],
        env: HashMap::default(),
        enabled: true,
    }
}

/// A call on its thread: what it answered and how long it took.
type Call = thread::JoinHandle<(Result<serde_json::Value, String>, Duration)>;

/// Start the server and begin a call to `wedged` on a thread. Returns the
/// registry and the call.
fn wedged_call() -> (Arc<McpRegistry>, Call) {
    let registry = Arc::new(McpRegistry::new());
    registry.start("slow", &config(), |_| None).expect("start");
    let caller = Arc::clone(&registry);
    let call = thread::spawn(move || {
        let started = Instant::now();
        let out = caller.call_remote_tool("slow", "wedged", serde_json::json!({}));
        (out, started.elapsed())
    });
    // Long enough for the call to be sent and waiting.
    thread::sleep(Duration::from_millis(500));
    (registry, call)
}

/// The chat's Stop ends the call, and the Settings list and the tool list
/// answer while it waits.
#[test]
fn stop_calls_ends_a_waiting_call_and_the_registry_answers_meanwhile() {
    let (registry, call) = wedged_call();

    let asked = Instant::now();
    assert_eq!(
        registry.summary("slow", &config()).status,
        McpServerStatus::Running
    );
    assert_eq!(registry.remote_tools().len(), 1);
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "the registry waited {:?} on a tool call",
        asked.elapsed()
    );

    registry.stop_calls();
    let (out, took) = call.join().expect("the call thread");
    let err = out.expect_err("a stopped call is not a success");
    assert!(err.contains("stopped"), "got: {err}");
    assert!(took < Duration::from_secs(5), "ended after {took:?}");

    // The next turn's calls run again: this one reaches the server and
    // waits, rather than being refused at once.
    registry.allow_calls();
    let caller = Arc::clone(&registry);
    let again =
        thread::spawn(move || caller.call_remote_tool("slow", "wedged", serde_json::json!({})));
    thread::sleep(Duration::from_millis(500));
    assert!(!again.is_finished(), "a call after allow_calls was refused");
    registry.stop_calls();
    assert!(again.join().expect("the call thread").is_err());
}

/// Stopping the server in Settings ends a call waiting on it, rather than
/// waiting out the call first.
#[test]
fn stopping_the_server_ends_a_waiting_call() {
    let (registry, call) = wedged_call();

    let asked = Instant::now();
    registry.stop("slow");
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "stop waited {:?} on the call",
        asked.elapsed()
    );
    let (out, took) = call.join().expect("the call thread");
    assert!(out.is_err(), "got: {out:?}");
    assert!(took < Duration::from_secs(5), "ended after {took:?}");
    assert_eq!(
        registry.summary("slow", &config()).status,
        McpServerStatus::Stopped
    );
}
