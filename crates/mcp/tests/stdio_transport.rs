//! End-to-end tests for the stdio JSON-RPC transport.
//!
//! Each test drives a real child process — `sh` scripts standing in for
//! MCP servers — so the framing, the deadline, and the stderr capture
//! are exercised the way a genuine server would exercise them. No mocks:
//! the failure modes we care about (a server that never answers, one
//! that dies during the handshake) only reproduce with a real pipe.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mcp::StdioClient;

/// Spawn `sh -c <script>` as if it were an MCP server.
fn spawn_script(script: &str) -> mcp::Result<StdioClient> {
    StdioClient::spawn(
        "sh",
        &["-c".to_string(), script.to_string()],
        &HashMap::new(),
        |_| None,
    )
}

/// A server that answers `initialize` correctly, then `tools/list`.
/// `sh` reads one request line at a time and replies with a canned
/// frame, which is all the client needs to complete a handshake.
const WELL_BEHAVED: &str = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"test-server"}}}\n' ;;
    *'"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","description":"Echo it","inputSchema":{"type":"object"}}]}}\n' ;;
  esac
done
"#;

#[test]
fn initialize_and_list_tools_round_trip() {
    let mut client = spawn_script(WELL_BEHAVED).expect("spawn");

    let name = client.initialize().expect("initialize");
    assert_eq!(name.as_deref(), Some("test-server"));

    let tools = client.list_tools().expect("tools/list");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(tools[0].description, "Echo it");
}

/// The regression this suite exists for: a server that accepts the
/// request and never answers must fail on the deadline instead of
/// blocking forever. Before the reader-thread change, `read_line`
/// blocked with no timeout — one wedged server held the registry mutex
/// and, transitively, the dispatcher and the whole agent loop.
///
/// Run with a short handshake budget so the test does not wait out the
/// real 60 s; what it proves is that the budget is honoured at all.
#[test]
fn unresponsive_server_times_out_instead_of_hanging() {
    // Reads stdin so the pipe stays open, but never writes a reply.
    let mut client = spawn_script("while IFS= read -r line; do :; done")
        .expect("spawn")
        .with_timeouts(Duration::from_secs(2), Duration::from_secs(1));

    let started = Instant::now();
    let err = client
        .initialize()
        .expect_err("must not succeed against a silent server");
    let elapsed = started.elapsed();

    let msg = err.to_string();
    assert!(
        msg.contains("did not respond within 2s"),
        "expected a timeout on the handshake budget, got: {msg}"
    );
    // Generous slack for a loaded CI box, while still failing loudly if
    // the deadline is ignored entirely.
    assert!(
        elapsed >= Duration::from_secs(2) && elapsed < Duration::from_secs(20),
        "timeout took {elapsed:?} — deadline is not being honoured"
    );
}

/// #340. The handshake has its own budget, longer than a request's,
/// because the first answer carries the server's whole cold start. Held
/// to the request budget, a server that simply took a while to start —
/// `npx` fetching its package, or Git-Bash's `sh` on a loaded Windows
/// runner — failed its first handshake and nothing else.
///
/// Here the server needs 2 s to start, the handshake may take 30 s and a
/// request 1 s: the handshake must succeed, and a request afterwards must
/// still be held to the shorter budget.
///
/// 30 s rather than something tighter, because this is the first test in
/// the file to spawn `sh`, and on Windows that is Git-Bash's, whose cold
/// start alone took the handshake past 6 s on CI — the very effect this
/// test is about. What the test needs is only that the 2 s start falls
/// between the two budgets, with room for the machine it runs on.
#[test]
fn a_slow_start_gets_the_handshake_budget_not_the_request_budget() {
    let mut client = spawn_script(
        r#"
sleep 2
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"slow-start"}}}\n' ;;
  esac
done
"#,
    )
    .expect("spawn")
    .with_timeouts(Duration::from_secs(30), Duration::from_secs(1));

    let name = client
        .initialize()
        .expect("a 2 s start is inside the 30 s handshake budget");
    assert_eq!(name.as_deref(), Some("slow-start"));

    // This server never answers `tools/list`.
    let started = Instant::now();
    let err = client
        .list_tools()
        .expect_err("tools/list is never answered");
    let elapsed = started.elapsed();
    assert!(
        err.to_string().contains("did not respond within 1s"),
        "expected a timeout on the request budget, got: {err}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "tools/list took {elapsed:?}: it must use the request budget, not the handshake's"
    );
}

/// A server that exits immediately closes stdout. The client must
/// report that rather than wait out the full deadline.
#[test]
fn server_that_exits_reports_closed_stdout() {
    let mut client = spawn_script("exit 0").expect("spawn");

    let started = Instant::now();
    let err = client.initialize().expect_err("must fail");
    let elapsed = started.elapsed();

    // Whether the failure surfaces as EOF on stdout or `EPIPE` on the
    // write depends on which side of the race the child loses, and both
    // mean the same thing. Assert on the condition, not the mechanism.
    assert!(
        err.to_string().contains("exited"),
        "expected a server-exited error, got: {err}"
    );
    assert!(
        elapsed.as_secs() < 10,
        "EOF should surface immediately, took {elapsed:?}"
    );
}

/// stderr used to be discarded, so a server that failed to start gave
/// the user nothing to act on. Its last lines are now folded into the
/// error message.
#[test]
fn stderr_is_surfaced_in_the_error_message() {
    let mut client =
        spawn_script("echo 'FATAL: GITHUB_TOKEN is not set' >&2; exit 1").expect("spawn");

    let err = client.initialize().expect_err("must fail");
    let msg = err.to_string();

    assert!(
        msg.contains("GITHUB_TOKEN is not set"),
        "stderr should be surfaced to the user, got: {msg}"
    );
}

/// Frames addressed to a different id (server-initiated notifications,
/// say) are skipped without consuming the caller's response.
#[test]
fn unrelated_frames_are_skipped() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","method":"notifications/message","params":{}}\n'
      printf '{"jsonrpc":"2.0","id":99,"result":{"ignored":true}}\n'
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"patient"}}}\n' ;;
  esac
done
"#;
    let mut client = spawn_script(script).expect("spawn");
    let name = client.initialize().expect("initialize");
    assert_eq!(name.as_deref(), Some("patient"));
}

/// A JSON-RPC error response surfaces as an `Err`, with the server's
/// own message preserved.
#[test]
fn jsonrpc_error_response_is_an_error() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"unsupported protocol version"}}\n' ;;
  esac
done
"#;
    let mut client = spawn_script(script).expect("spawn");
    let err = client.initialize().expect_err("must fail");
    assert!(
        err.to_string().contains("unsupported protocol version"),
        "server error message should be preserved, got: {err}"
    );
}

/// A missing `<keychain:slot>` secret fails before the child is
/// spawned, so the user gets the precise slot name rather than a
/// server that starts and then mysteriously misbehaves.
#[test]
fn unresolved_keychain_placeholder_fails_before_spawn() {
    let mut env = HashMap::new();
    env.insert("TOKEN".to_string(), "<keychain:absent_slot>".to_string());

    let result = StdioClient::spawn("sh", &["-c".to_string(), "true".to_string()], &env, |_| {
        None
    });
    let msg = match result {
        Ok(_) => panic!("must not spawn with an unresolved secret"),
        Err(e) => e.to_string(),
    };
    assert!(msg.contains("absent_slot"), "got: {msg}");
    assert!(msg.contains("TOKEN"), "got: {msg}");
}

/// Each side numbers its own requests, so a server's request can carry the
/// same id as ours. It has a `method`, so it is not our response.
#[test]
fn a_server_request_with_our_id_is_not_our_response() {
    let mut client = spawn_script(
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"method":"ping"}\n'
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"pinger"}}}\n' ;;
  esac
done
"#,
    )
    .expect("spawn");

    let name = client.initialize().expect("initialize");
    assert_eq!(name.as_deref(), Some("pinger"));
}

/// A line on stdout that is not JSON, such as a startup banner, is skipped.
#[test]
fn a_banner_on_stdout_does_not_fail_the_handshake() {
    let mut client = spawn_script(
        r#"
echo 'Server v1.0 listening on stdio'
printf '\377\376 not utf-8\n'
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      echo 'loading...'
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"chatty"}}}\n' ;;
  esac
done
"#,
    )
    .expect("spawn");

    let name = client.initialize().expect("initialize");
    assert_eq!(name.as_deref(), Some("chatty"));
}

/// Skipping lines must not extend the budget: a server that prints forever
/// and never answers still times out.
#[test]
fn endless_noise_on_stdout_still_times_out() {
    let mut client = spawn_script("while :; do echo noise; sleep 0.01; done")
        .expect("spawn")
        .with_timeouts(Duration::from_secs(2), Duration::from_secs(1));

    let started = Instant::now();
    let err = client.initialize().expect_err("no response ever comes");
    assert!(err.to_string().contains("did not respond"), "got: {err}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// #1461. A tool call waits on its own budget, longer than a request's: a
/// tool that does real work took longer than the 10 s every request had.
/// Here the tool answers after 2 s while a request may take 1 s; the call
/// must still succeed, and `tools/list` must still be held to 1 s.
#[test]
fn a_tool_call_gets_the_tool_call_budget_not_the_request_budget() {
    let mut client = spawn_script(
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"slow-tool"}}}\n' ;;
    *'"tools/call"'*)
      sleep 2
      printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"done"}]}}\n' ;;
  esac
done
"#,
    )
    .expect("spawn")
    .with_timeouts(Duration::from_secs(30), Duration::from_secs(1))
    .with_tool_call_timeout(Duration::from_secs(30));
    client.initialize().expect("initialize");

    let out = client
        .call_tool("slow", serde_json::json!({}))
        .expect("a 2 s tool is inside the 30 s tool-call budget");
    assert_eq!(out["content"][0]["text"], "done");

    let err = client
        .list_tools()
        .expect_err("tools/list is not answered, and has only the request budget");
    assert!(err.to_string().contains("within 1s"), "got: {err}");
}

/// #1461. With a wait of minutes, Stop must end it: the call returns within
/// moments of its `stopped` check turning true, and the server is sent
/// `notifications/cancelled` for that request, as the MCP spec asks.
#[test]
fn stopping_a_tool_call_ends_the_wait_and_tells_the_server() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = dir.path().join("cancelled.txt");
    let script = format!(
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":1,"result":{{"serverInfo":{{"name":"never-answers"}}}}}}\n' ;;
    *'notifications/cancelled'*)
      printf '%s\n' "$line" >> '{}' ;;
  esac
done
"#,
        seen.display().to_string().replace('\\', "/")
    );
    let mut client = spawn_script(&script).expect("spawn");
    client.initialize().expect("initialize");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let presser = std::sync::Arc::clone(&stop);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        presser.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    let started = Instant::now();
    let err = client
        .call_tool_until("wedged", serde_json::json!({}), &|| {
            stop.load(std::sync::atomic::Ordering::SeqCst)
        })
        .expect_err("a stopped call is not a success");
    let elapsed = started.elapsed();
    assert!(err.to_string().contains("stopped"), "got: {err}");
    assert!(
        elapsed < Duration::from_secs(5),
        "the call ended {elapsed:?} after it began, not soon after the stop"
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    let line = loop {
        if let Ok(text) = std::fs::read_to_string(&seen) {
            if !text.is_empty() {
                break text;
            }
        }
        assert!(Instant::now() < deadline, "the server was never told");
        std::thread::sleep(Duration::from_millis(50));
    };
    let frame: serde_json::Value = serde_json::from_str(line.trim()).expect("one JSON frame");
    assert_eq!(frame["method"], "notifications/cancelled");
    assert_eq!(frame["params"]["requestId"], 2, "the call's own id");
    assert!(frame.get("id").is_none(), "a notification has no id");
}

/// #1461. A tool call that runs out of its budget is cancelled too, as the
/// MCP spec asks of a sender that stops waiting, with the reason.
#[test]
fn a_tool_call_that_times_out_tells_the_server() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = dir.path().join("cancelled.txt");
    let script = format!(
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":1,"result":{{"serverInfo":{{"name":"never-answers"}}}}}}\n' ;;
    *'notifications/cancelled'*)
      printf '%s\n' "$line" >> '{}' ;;
  esac
done
"#,
        seen.display().to_string().replace('\\', "/")
    );
    let mut client = spawn_script(&script)
        .expect("spawn")
        .with_tool_call_timeout(Duration::from_secs(1));
    client.initialize().expect("initialize");

    let err = client
        .call_tool("wedged", serde_json::json!({}))
        .expect_err("no answer ever comes");
    assert!(err.to_string().contains("within 1s"), "got: {err}");

    let deadline = Instant::now() + Duration::from_secs(10);
    let line = loop {
        if let Ok(text) = std::fs::read_to_string(&seen) {
            if !text.is_empty() {
                break text;
            }
        }
        assert!(Instant::now() < deadline, "the server was never told");
        std::thread::sleep(Duration::from_millis(50));
    };
    let frame: serde_json::Value = serde_json::from_str(line.trim()).expect("one JSON frame");
    assert_eq!(frame["params"]["requestId"], 2);
    assert_eq!(frame["params"]["reason"], "timed out");
}
