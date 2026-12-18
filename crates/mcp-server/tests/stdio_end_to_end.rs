//! `edytlab-mcp` driven over stdio on a fixture project, as a legacy client
//! (`crates/mcp`'s `StdioClient`, which sends `initialize`) and as a modern
//! one (rmcp's client, which probes `server/discover`).

mod support;

use std::collections::HashMap;
use std::process::{Command, Stdio};

use mcp::StdioClient;
use mcp_server::tier::READ;
use rmcp::{
    model::{
        CallToolRequestParams, ClientCapabilities, Implementation, ProtocolVersion,
        RequestMetaObject,
    },
    service::{ClientLifecycleMode, ClientServiceExt},
    transport::{ConfigureCommandExt, TokioChildProcess},
    ClientHandler,
};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_edytlab-mcp");

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    support::fixture_project(dir.path());
    dir
}

fn args(dir: &std::path::Path) -> Vec<String> {
    vec![
        "--project".into(),
        dir.to_string_lossy().into_owned(),
        "--mode".into(),
        "read".into(),
    ]
}

/// The text of a `tools/call` result's first content block.
fn text_of(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text in {result}"))
        .to_string()
}

#[test]
fn a_legacy_client_lists_and_calls_the_read_tools() {
    let dir = project();
    let mut client = StdioClient::spawn(BIN, &args(dir.path()), &HashMap::new(), |_| None)
        .expect("spawn edytlab-mcp");
    let name = client.initialize().expect("legacy initialize");
    assert_eq!(name.as_deref(), Some("edytlab"));

    let listed = client.list_tools().expect("tools/list");
    let mut names: Vec<String> = listed.iter().map(|t| t.name.clone()).collect();
    names.sort();
    assert_eq!(names, READ.to_vec());
    assert!(listed.iter().all(|t| t.schema["type"] == "object"));

    let session = client
        .call_tool("list_session", json!({ "what": "tracks" }))
        .expect("list_session");
    assert_ne!(session["isError"], json!(true), "{session}");
    assert!(
        text_of(&session).contains("tone") || text_of(&session).contains("440"),
        "{session}"
    );

    let measured = client.call_tool("measure", json!({})).expect("measure");
    assert_ne!(measured["isError"], json!(true), "{measured}");
    assert!(
        text_of(&measured).contains("peak") || text_of(&measured).contains("lufs"),
        "{measured}"
    );

    // A tool outside the tier is a protocol error, not a result.
    assert!(client
        .call_tool("gain", json!({ "track": 0, "gain_db": 3 }))
        .is_err());
}

#[derive(Clone, Default)]
struct Probe;
impl ClientHandler for Probe {}

#[tokio::test(flavor = "multi_thread")]
async fn a_modern_client_discovers_lists_and_calls_the_read_tools() {
    let dir = project();
    let transport = TokioChildProcess::new(tokio::process::Command::new(BIN).configure(|cmd| {
        cmd.args(args(dir.path())).stderr(Stdio::null());
    }))
    .expect("spawn edytlab-mcp");
    // The modern era: `server/discover`, no `initialize`. (`ServiceExt::serve`
    // would send `initialize`.)
    let client = Probe
        .serve_with_lifecycle(
            transport,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("connect with server/discover");

    // The discovery result again, asked for by hand.
    let mut meta = RequestMetaObject::new();
    meta.set_protocol_version(ProtocolVersion::V_2026_07_28);
    meta.set_client_info(Implementation::new("e2e", "0"));
    meta.set_client_capabilities(ClientCapabilities::default());
    let discovered = client.discover(meta).await.expect("server/discover");
    assert_eq!(
        discovered.server_info().expect("server info").name,
        "edytlab"
    );
    assert!(discovered
        .supported_versions
        .contains(&ProtocolVersion::V_2026_07_28));

    let tools = client.list_all_tools().await.expect("tools/list");
    let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names, READ.to_vec());
    assert!(tools
        .iter()
        .all(|t| t.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true)));

    let mut call = CallToolRequestParams::new("list_session");
    call.arguments = json!({ "what": "tracks" }).as_object().cloned();
    let session = client.call_tool(call).await.expect("list_session");
    assert_ne!(session.is_error, Some(true), "{session:?}");

    let measured = client
        .call_tool(CallToolRequestParams::new("measure"))
        .await
        .expect("measure");
    assert_ne!(measured.is_error, Some(true), "{measured:?}");

    let denied = client.call_tool(CallToolRequestParams::new("gain")).await;
    assert!(denied.is_err(), "{denied:?}");
    client.cancel().await.expect("close");
}

#[test]
fn a_missing_mode_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new(BIN)
        .args(["--project", &dir.path().to_string_lossy()])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "nothing but MCP on stdout");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--mode is required") && err.contains("stage 2"),
        "{err}"
    );
}

#[test]
fn edit_and_full_are_refused_until_the_lock_exists() {
    let dir = tempfile::tempdir().expect("tempdir");
    for mode in ["edit", "full"] {
        let out = Command::new(BIN)
            .args(["--project", &dir.path().to_string_lossy(), "--mode", mode])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2), "{mode}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("not available yet"), "{err}");
    }
}

/// The two handshakes on the wire, with no SDK client in between: a legacy
/// `initialize` and a modern `server/discover`, to one process each.
#[test]
fn the_wire_answers_initialize_and_server_discover() {
    use std::io::{BufRead, BufReader, Write};

    let dir = project();
    let ask = |request: Value| -> Value {
        let mut child = Command::new(BIN)
            .args(args(dir.path()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn");
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "{request}").expect("write");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("read");
        // Closing stdin ends the server.
        drop(stdin);
        let _ = child.wait();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    };

    let legacy = ask(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "wire", "version": "0" }
        }
    }));
    assert_eq!(
        legacy["result"]["serverInfo"]["name"], "edytlab",
        "{legacy}"
    );
    assert!(
        legacy["result"]["capabilities"]["tools"].is_object(),
        "{legacy}"
    );

    let modern = ask(json!({
        "jsonrpc": "2.0", "id": 1, "method": "server/discover",
        "params": { "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "wire", "version": "0" },
            "io.modelcontextprotocol/clientCapabilities": {}
        } }
    }));
    let versions = modern["result"]["supportedVersions"].to_string();
    assert!(
        versions.contains("2026-07-28") && versions.contains("2025-11-25"),
        "{modern}"
    );
    assert!(
        modern["result"]["capabilities"]["tools"].is_object(),
        "{modern}"
    );
}

/// Reads are confined to the project and the `--import-dir` roots.
#[test]
fn a_read_outside_the_roots_is_a_tool_error_and_one_inside_is_not() {
    let dir = project();
    let outside = tempfile::tempdir().expect("outside");
    let wav = outside.path().join("a.wav");
    std::fs::write(&wav, b"RIFF").expect("write");

    let mut client =
        StdioClient::spawn(BIN, &args(dir.path()), &HashMap::new(), |_| None).expect("spawn");
    client.initialize().expect("initialize");
    let refused = client
        .call_tool("analyze_track", json!({ "path": wav.to_string_lossy() }))
        .expect("answered");
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(text_of(&refused).contains("--import-dir"), "{refused}");
    // `..` out of the project is judged by where it lands.
    let up = client
        .call_tool("analyze_track", json!({ "path": "../a.wav" }))
        .expect("answered");
    assert_eq!(up["isError"], json!(true), "{up}");
    drop(client);

    let mut allowed_args = args(dir.path());
    allowed_args.extend([
        "--import-dir".into(),
        outside.path().to_string_lossy().into_owned(),
    ]);
    let mut client =
        StdioClient::spawn(BIN, &allowed_args, &HashMap::new(), |_| None).expect("spawn");
    client.initialize().expect("initialize");
    let reached = client
        .call_tool("analyze_track", json!({ "path": wav.to_string_lossy() }))
        .expect("answered");
    // The file is not decodable audio, so the tool says so; the point is that
    // the resolver let it through.
    assert!(!text_of(&reached).contains("--import-dir"), "{reached}");
}
