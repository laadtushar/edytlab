//! The handler, the path resolver and the tier parser driven in this process,
//! with no child process: the stdio end-to-end tests spawn the binary, which
//! coverage does not instrument.

mod support;

use std::path::PathBuf;

use mcp_server::paths::Roots;
use mcp_server::tier::READ;
use mcp_server::{EdytlabServer, Mode};
use rmcp::{model::CallToolRequestParams, ClientHandler, ServiceExt};
use serde_json::{json, Value};
use tools::ToolResult;

fn server(dir: &std::path::Path) -> EdytlabServer {
    EdytlabServer::new(Mode::Read, dir.to_path_buf(), &[], &[]).expect("server")
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    support::fixture_project(dir.path());
    dir
}

// ---- tier ----

#[test]
fn mode_parses_read_and_edit_and_names_the_stage_for_full() {
    assert_eq!("read".parse::<Mode>(), Ok(Mode::Read));
    assert_eq!(Mode::Read.to_string(), "read");
    assert_eq!("edit".parse::<Mode>(), Ok(Mode::Edit));
    let why = "full".parse::<Mode>().unwrap_err();
    assert!(why.contains("full") && why.contains("stage 3"), "{why}");
    let why = "bogus".parse::<Mode>().unwrap_err();
    assert!(why.contains("unknown mode `bogus`"), "{why}");
    assert_eq!(Mode::Read.tools(), READ.as_slice());
}

// ---- paths ----

#[test]
fn roots_refuse_a_project_or_import_dir_that_does_not_exist() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("nope");
    let why = Roots::new(&missing, &[], &[]).unwrap_err();
    assert!(why.starts_with("the project folder"), "{why}");
    let why = Roots::new(dir.path(), &[missing], &[]).unwrap_err();
    assert!(why.starts_with("the --import-dir"), "{why}");
}

#[test]
fn resolve_read_joins_relative_paths_and_judges_where_they_land() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(dir.path().join("in.wav"), b"x").unwrap();
    std::fs::write(outside.path().join("out.wav"), b"x").unwrap();
    let roots = Roots::new(dir.path(), &[], &[]).unwrap();

    let real = roots.resolve_read("in.wav").expect("inside");
    assert_eq!(real, roots.project().join("in.wav"));
    // Absolute, but outside every root.
    let why = roots
        .resolve_read(&outside.path().join("out.wav").to_string_lossy())
        .unwrap_err();
    assert!(why.contains("outside the project folder"), "{why}");
    // A file that does not exist cannot be canonicalised.
    let why = roots.resolve_read("missing.wav").unwrap_err();
    assert!(why.contains("cannot be read"), "{why}");

    let with_import = Roots::new(dir.path(), &[PathBuf::from(outside.path())], &[]).unwrap();
    assert!(with_import
        .resolve_read(&outside.path().join("out.wav").to_string_lossy())
        .is_ok());
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_project_is_judged_by_its_target() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("o.wav"), b"x").unwrap();
    std::os::unix::fs::symlink(outside.path().join("o.wav"), dir.path().join("link.wav")).unwrap();
    let roots = Roots::new(dir.path(), &[], &[]).unwrap();
    assert!(roots.resolve_read("link.wav").is_err());
}

#[test]
fn resolve_args_rewrites_only_the_path_arguments_of_the_named_tool() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.wav"), b"x").unwrap();
    let roots = Roots::new(dir.path(), &[], &[]).unwrap();

    let mut args = json!({ "path": "a.wav", "other": "keep" });
    roots.resolve_args("analyze_track", &mut args).unwrap();
    assert_eq!(
        args["path"],
        json!(roots.project().join("a.wav").to_string_lossy())
    );
    assert_eq!(args["other"], "keep");

    // A tool with no path argument is untouched, as is an absent or
    // non-string value (the tool's own schema check reports those).
    let mut untouched = json!({ "path": "does-not-exist" });
    roots.resolve_args("measure", &mut untouched).unwrap();
    assert_eq!(untouched["path"], "does-not-exist");
    let mut absent = json!({});
    roots.resolve_args("diarize", &mut absent).unwrap();
    assert_eq!(absent, json!({}));
    let mut number = json!({ "path": 7 });
    roots.resolve_args("diarize", &mut number).unwrap();
    assert_eq!(number["path"], 7);

    let mut bad = json!({ "path": "missing.wav" });
    assert!(roots.resolve_args("analyze_track", &mut bad).is_err());
}

// ---- server ----

#[test]
fn a_server_refuses_a_project_folder_that_does_not_exist() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("nope");
    assert!(EdytlabServer::new(Mode::Read, missing, &[], &[]).is_err());
}

#[test]
fn the_server_lists_the_read_tier_alphabetically_and_marks_it_read_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = server(dir.path());
    assert_eq!(server.mode(), Mode::Read);
    let names: Vec<&str> = server.tools().iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, READ.to_vec());
    for tool in server.tools() {
        assert_eq!(
            tool.annotations.as_ref().and_then(|a| a.read_only_hint),
            Some(true),
            "{}",
            tool.name
        );
        assert!(tool.input_schema.contains_key("type"), "{}", tool.name);
    }
}

#[test]
fn dispatch_refuses_a_tool_outside_the_tier_as_a_protocol_error() {
    let dir = fixture();
    let err = server(dir.path())
        .dispatch_blocking("gain", json!({}))
        .unwrap_err();
    assert!(err.message.contains("unknown tool: gain"), "{err:?}");
}

#[test]
fn dispatch_turns_a_refused_path_into_a_result_the_model_can_read() {
    let dir = fixture();
    match server(dir.path())
        .dispatch_blocking(
            "analyze_track",
            json!({ "path": "/definitely/not/here.wav" }),
        )
        .expect("answered")
    {
        ToolResult::Error(why) => assert!(why.contains("cannot be read"), "{why}"),
        ToolResult::Ok(v) => panic!("expected a refusal, got {v}"),
    }
}

#[test]
fn dispatch_reports_a_project_that_cannot_be_opened() {
    // The folder exists when the server starts (as it must) and is gone by
    // the first call: the per-call read-only open refuses it.
    let dir = tempfile::tempdir().expect("tempdir");
    let server = server(dir.path());
    drop(dir);
    match server
        .dispatch_blocking("measure", json!({}))
        .expect("answered")
    {
        ToolResult::Error(why) => {
            assert!(why.starts_with("the project could not be opened"), "{why}")
        }
        ToolResult::Ok(v) => panic!("expected an open error, got {v}"),
    }
}

#[test]
fn dispatch_maps_a_schema_violation_to_invalid_params() {
    let dir = fixture();
    let err = server(dir.path())
        .dispatch_blocking("list_session", json!({ "what": 12345 }))
        .unwrap_err();
    assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS, "{err:?}");
}

#[test]
fn dispatch_runs_a_read_tool_on_the_fixture() {
    let dir = fixture();
    match server(dir.path())
        .dispatch_blocking("list_session", json!({ "what": "tracks" }))
        .expect("answered")
    {
        ToolResult::Ok(v) => assert!(v.to_string().contains("tone"), "{v}"),
        ToolResult::Error(why) => panic!("{why}"),
    }
}

// ---- the handler, through an in-memory transport ----

#[derive(Clone, Default)]
struct Probe;
impl ClientHandler for Probe {}

fn text(result: &rmcp::model::CallToolResult) -> String {
    result.content[0]
        .as_text()
        .unwrap_or_else(|| panic!("not text: {result:?}"))
        .text
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn call_tool_renders_values_and_failures_over_an_in_memory_transport() {
    let dir = fixture();
    let (client_io, server_io) = tokio::io::duplex(1 << 16);
    let srv = server(dir.path());
    let serving = tokio::spawn(async move {
        let running = srv.serve(server_io).await.expect("serve");
        let _ = running.waiting().await;
    });
    let client = Probe.serve(client_io).await.expect("connect");

    let info = client.peer_info().expect("server info");
    assert_eq!(info.server_info.as_ref().expect("name").name, "edytlab");
    assert!(info
        .instructions
        .as_deref()
        .is_some_and(|i| i.contains("Read-only")));

    let tools = client.list_all_tools().await.expect("tools/list");
    assert_eq!(tools.len(), READ.len());

    // A structured value is sent as its JSON text.
    let mut call = CallToolRequestParams::new("list_session");
    call.arguments = json!({ "what": "tracks" }).as_object().cloned();
    let ok = client.call_tool(call).await.expect("list_session");
    assert_ne!(ok.is_error, Some(true));
    let body: Result<Value, _> = serde_json::from_str(&text(&ok));
    assert!(body.is_ok() || text(&ok).contains("tone"), "{ok:?}");

    // A tool failure is a result flagged as an error, not a protocol error.
    let mut call = CallToolRequestParams::new("analyze_track");
    call.arguments = json!({ "path": "nope.wav" }).as_object().cloned();
    let failed = client.call_tool(call).await.expect("answered");
    assert_eq!(failed.is_error, Some(true));
    assert!(text(&failed).contains("cannot be read"), "{failed:?}");

    // An unlisted tool is a protocol error.
    assert!(client
        .call_tool(CallToolRequestParams::new("gain"))
        .await
        .is_err());

    client.cancel().await.ok();
    serving.abort();
}
