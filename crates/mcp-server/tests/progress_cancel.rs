//! ADR 0010, stage 3: a long tool reports `notifications/progress` to a client
//! that sent a `progressToken`, and `notifications/cancelled` stops it at its
//! next checkpoint and leaves no node.
//!
//! In process, over a pipe, because the tools' progress sink and cancel switch
//! are process-wide and the test needs a tool that runs long enough to
//! cancel: `slow_edit`, registered through the test seam
//! [`EdytlabServer::with_dispatcher`]. It follows the contract of the real
//! long tools (`progress::begin`, `report` per step, `cancelled` at each
//! checkpoint) and, if it is not stopped, appends a node by running `gain`.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcp_server::{EdytlabServer, Mode};
use rmcp::{
    model::{CallToolRequestParams, ProgressNotificationParam},
    service::NotificationContext,
    ClientHandler, RoleClient, ServiceExt,
};
use serde_json::{json, Value};
use tools::{Tool, ToolContext, ToolDispatcher, ToolResult};

struct SlowEdit;

impl Tool for SlowEdit {
    fn name(&self) -> &'static str {
        "slow_edit"
    }
    fn schema(&self) -> Value {
        json!({
            "name": "slow_edit",
            "description": "Test tool: steps, then a gain edit unless cancelled.",
            "input_schema": {
                "type": "object",
                "properties": { "steps": { "type": "integer", "minimum": 1 } },
                "required": ["steps"],
                "additionalProperties": false,
            },
        })
    }
    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> tools::Result<ToolResult> {
        let steps = args["steps"].as_u64().unwrap_or(1);
        tools::progress::begin();
        for i in 0..steps {
            tools::progress::report(json!({
                "kind": "slow_edit", "index": i, "total": steps, "file": format!("step {i}"),
            }));
            std::thread::sleep(Duration::from_millis(20));
            if tools::progress::cancelled() {
                return Ok(ToolResult::Error("cancelled; nothing was changed".into()));
            }
        }
        ToolDispatcher::default_dispatcher().invoke("gain", json!({ "track": 0, "db": 1.0 }), ctx)
    }
}

#[derive(Clone, Default)]
struct Listener {
    seen: Arc<Mutex<Vec<ProgressNotificationParam>>>,
}

impl ClientHandler for Listener {
    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.seen.lock().unwrap().push(params);
    }
}

/// Process-wide switches: one test at a time.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    dir: tempfile::TempDir,
    listener: Listener,
    client: rmcp::service::RunningService<RoleClient, Listener>,
}

async fn start() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    support::fixture_project(dir.path());
    let mut dispatcher = ToolDispatcher::default_dispatcher();
    dispatcher.register(Box::new(SlowEdit));
    let server = EdytlabServer::with_dispatcher(
        Mode::Edit,
        dir.path().to_path_buf(),
        &[],
        &[],
        dispatcher,
        &["slow_edit"],
    )
    .expect("edit server");
    let (a, b) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        let running = server.serve(a).await.expect("serve");
        let _ = running.waiting().await;
    });
    let listener = Listener::default();
    let client = listener.clone().serve(b).await.expect("connect");
    Fixture {
        dir,
        listener,
        client,
    }
}

fn slow(steps: u64) -> CallToolRequestParams {
    let mut call = CallToolRequestParams::new("slow_edit");
    call.arguments = json!({ "steps": steps }).as_object().cloned();
    call
}

/// How many nodes the project holds, read from disk.
fn nodes(dir: &std::path::Path) -> usize {
    session::Store::open_read_only(dir)
        .expect("open")
        .list_nodes()
        .expect("nodes")
        .len()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_tool_reports_progress_to_a_client_that_asked() {
    let _turn = TURN.lock().await;
    let f = start().await;
    let before = nodes(f.dir.path());
    let done = f.client.call_tool(slow(4)).await.expect("slow_edit");
    assert_ne!(done.is_error, Some(true), "{done:?}");
    // Notifications arrive before the response on the one pipe; give the
    // client's loop a moment to hand the last one over.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let seen = f.listener.seen.lock().unwrap().clone();
    assert!(seen.len() >= 4, "one per step at least: {seen:?}");
    let mut last = 0.0;
    for p in &seen {
        assert!(p.progress > last, "progress rises: {seen:?}");
        last = p.progress;
    }
    assert!(seen[0].message.as_deref().unwrap().contains("slow_edit"));
    assert_eq!(seen[0].total, Some(4.0));
    assert!(seen
        .iter()
        .all(|p| p.progress_token == seen[0].progress_token));
    assert_eq!(
        nodes(f.dir.path()),
        before + 1,
        "the finished edit is one node"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_stops_the_tool_at_its_checkpoint_and_leaves_no_node() {
    let _turn = TURN.lock().await;
    let f = start().await;
    let before = nodes(f.dir.path());

    // 500 steps of 20 ms is ten seconds; dropping the client's call sends
    // `notifications/cancelled` once the first step has reported.
    let peer = f.client.peer().clone();
    let call = tokio::spawn(async move { peer.call_tool(slow(500)).await });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f.listener.seen.lock().unwrap().is_empty() {
        assert!(std::time::Instant::now() < until, "no progress arrived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    call.abort();
    let _ = call.await;

    // A read call queues behind the cancelled tool's store lock, so it
    // answers only once the tool has stopped.
    let started = std::time::Instant::now();
    let listed = f
        .client
        .call_tool({
            let mut c = CallToolRequestParams::new("list_session");
            c.arguments = json!({ "what": "tracks" }).as_object().cloned();
            c
        })
        .await
        .expect("list_session");
    assert_ne!(listed.is_error, Some(true), "{listed:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the tool stopped at its next checkpoint, not after ten seconds"
    );
    assert!(
        tools::progress::cancelled(),
        "the process-wide switch was set"
    );
    assert_eq!(
        nodes(f.dir.path()),
        before,
        "a cancelled call appends no node"
    );
    assert!(
        f.listener.seen.lock().unwrap().len() < 500,
        "it did not run to the end"
    );
}
