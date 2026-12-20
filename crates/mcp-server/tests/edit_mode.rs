//! ADR 0010, stage 2: `edit` mode and the lock across processes, with
//! `edytlab-mcp` as a real second process. The test process stands in for the
//! window: it opens the project through `session`, as the window does.

mod support;

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use mcp::StdioClient;
use mcp_server::tier::{EDIT, READ};
use serde_json::{json, Value};
use session::Error;

const BIN: &str = env!("CARGO_BIN_EXE_edytlab-mcp");

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    support::fixture_project(dir.path());
    dir
}

fn args(dir: &Path, mode: Option<&str>) -> Vec<String> {
    let mut args = vec!["--project".to_string(), dir.to_string_lossy().into_owned()];
    if let Some(mode) = mode {
        args.extend(["--mode".to_string(), mode.to_string()]);
    }
    args
}

fn server(dir: &Path, mode: Option<&str>) -> StdioClient {
    let mut client = StdioClient::spawn(BIN, &args(dir, mode), &HashMap::new(), |_| None)
        .expect("spawn edytlab-mcp");
    client.initialize().expect("initialize");
    client
}

/// Open the project the way the window does, waiting for a server that was
/// just killed to let go of its lock.
fn open_when_free(dir: &Path) -> session::LiveStore {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match session::Store::open_shared(dir) {
            Ok(store) => return store,
            Err(Error::OpenElsewhere { .. }) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("the project did not open: {e}"),
        }
    }
}

fn text_of(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text in {result}"))
        .to_string()
}

#[test]
fn the_default_mode_is_edit_and_lists_the_edit_tier() {
    let dir = project();
    let mut client = server(dir.path(), None);
    let mut names: Vec<String> = client
        .list_tools()
        .expect("tools/list")
        .iter()
        .map(|t| t.name.clone())
        .collect();
    names.sort();
    let mut want: Vec<String> = READ
        .iter()
        .chain(EDIT.iter())
        .map(|s| s.to_string())
        .collect();
    want.sort();
    assert_eq!(names, want);
}

#[test]
fn a_server_is_refused_while_the_window_has_the_project() {
    let dir = project();
    let window = session::Store::open_shared(dir.path()).expect("the window opens it");

    for mode in [None, Some("edit")] {
        let out = Command::new(BIN)
            .args(args(dir.path(), mode))
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2), "{mode:?}");
        assert!(out.stdout.is_empty(), "nothing but MCP on stdout");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("is open in") && err.contains(&format!("pid {}", std::process::id())),
            "the refusal names the holder: {err}"
        );
        assert!(err.contains("--mode read"), "and says what works: {err}");
    }

    // `read` works beside the window, and sees what it has saved.
    let mut reader = server(dir.path(), Some("read"));
    let session = reader
        .call_tool("list_session", json!({ "what": "tracks" }))
        .expect("list_session");
    assert_ne!(session["isError"], json!(true), "{session}");
    drop(reader);

    // Once the window lets go, the server can have it.
    drop(window);
    let edit = server(dir.path(), None);
    drop(edit);
}

#[test]
fn the_window_is_refused_while_an_edit_server_has_the_project() {
    let dir = project();
    let edit = server(dir.path(), Some("edit"));

    match session::Store::open_shared(dir.path()) {
        Err(Error::OpenElsewhere { holder, .. }) => {
            assert!(holder.contains("edytlab-mcp"), "{holder}");
        }
        other => panic!("expected OpenElsewhere, got {:?}", other.map(|_| ())),
    }
    assert!(matches!(
        session::Store::open_private(dir.path()),
        Err(Error::OpenElsewhere { .. })
    ));

    // A second server in either mode that writes is refused too; a read one
    // runs beside it.
    let second = Command::new(BIN)
        .args(args(dir.path(), Some("edit")))
        .output()
        .expect("run");
    assert_eq!(second.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&second.stderr).contains("edytlab-mcp"));
    let mut reader = server(dir.path(), Some("read"));
    reader
        .call_tool("list_session", json!({ "what": "tracks" }))
        .expect("a read server runs beside an edit server");
    session::Store::open_read_only(dir.path()).expect("a read-only open needs no lock");
    drop(reader);

    drop(edit);
    drop(open_when_free(dir.path()));
}

#[test]
fn an_edit_appends_a_node_a_reopened_store_reads_and_undo_still_reaches_the_old_head() {
    let dir = project();
    // What the window had when it closed: a head and its saved undo path.
    let before = {
        let window = open_when_free(dir.path());
        let head = window
            .lock()
            .unwrap()
            .head()
            .expect("the fixture has a head");
        let saved = session::trail::HeadTrail {
            head: Some(head.to_hex()),
            trail: vec![],
            redo: vec![],
        };
        assert!(session::trail::write_trail(dir.path(), &saved).unwrap());
        head
    };

    let mut edit = server(dir.path(), Some("edit"));
    let made = edit
        .call_tool(
            "generate_tone",
            json!({ "frequency_hz": 220.0, "duration_sec": 0.5, "amplitude": 0.25 }),
        )
        .expect("generate_tone");
    assert_ne!(made["isError"], json!(true), "{}", text_of(&made));
    // The edit is on disk before the server goes: nodes whole, head last.
    drop(edit);

    let reopened = open_when_free(dir.path());
    let store = reopened.lock().unwrap();
    let after = store.head().expect("a head");
    assert_ne!(after, before, "the edit appended a node");
    let node = store.get(after).expect("the new head is a node");
    assert_eq!(
        node.parent,
        Some(before),
        "it is one step after the old head"
    );

    // The window's saved path ends at the old head, not the new one, so it
    // does not claim to be the path to this head (`headTrail.ts` takes a
    // saved path only if it ends at the head it opened), and undo falls back
    // to the node's parent, which is the head from before the server.
    let saved = session::trail::read_trail(dir.path());
    assert_eq!(saved.head, Some(before.to_hex()));
    assert_ne!(saved.head, Some(after.to_hex()));
}

#[test]
fn an_edit_server_refuses_an_export_and_a_history_rewrite() {
    let dir = project();
    let mut client = server(dir.path(), None);
    let listed: Vec<String> = client
        .list_tools()
        .expect("tools/list")
        .into_iter()
        .map(|t| t.name)
        .collect();
    for name in [
        "render_final",
        "export_transcript",
        "export_recipe",
        "export_multiple",
        "revert_to",
        "compact_session",
        "batch_apply",
        "apply_recipe",
    ] {
        assert!(!listed.iter().any(|n| n == name), "{name} is listed");
        assert!(
            client.call_tool(name, json!({})).is_err(),
            "{name} must be refused as an unknown tool"
        );
    }
    assert!(!dir.path().join("exports").exists());
}

#[test]
fn a_load_in_edit_mode_is_confined_like_a_read() {
    let dir = project();
    let outside = tempfile::tempdir().expect("outside");
    let wav = outside.path().join("a.wav");
    std::fs::write(&wav, b"RIFF").expect("write");

    let mut client = server(dir.path(), None);
    let refused = client
        .call_tool("load", json!({ "path": wav.to_string_lossy() }))
        .expect("answered");
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(text_of(&refused).contains("--import-dir"), "{refused}");
}

/// ADR 0010, question 5: an edit server says once, on stderr, what the lock
/// does not cover; a read server has nothing to say.
#[test]
fn an_edit_server_warns_about_older_windows_on_start_and_a_read_server_does_not() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let dir = project();
    for (mode, warns) in [
        (Some("edit"), true),
        (Some("full"), true),
        (None, true),
        (Some("read"), false),
    ] {
        let mut child = Command::new(BIN)
            .args(args(dir.path(), mode))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let stdin = child.stdin.take().expect("stdin");
        let mut stderr = String::new();
        if warns {
            BufReader::new(child.stderr.take().expect("stderr"))
                .read_line(&mut stderr)
                .expect("a line of stderr");
        }
        // Closing stdin ends the server; what is left on stderr is read after.
        drop(stdin);
        let out = child.wait_with_output().expect("exit");
        let rest = String::from_utf8_lossy(&out.stderr);
        let all = format!("{stderr}{rest}");
        assert!(out.stdout.is_empty(), "nothing but MCP on stdout");
        if warns {
            assert!(
                all.contains("v0.10.0 or later") && all.contains("older edytlab window"),
                "{mode:?}: {all}"
            );
            assert_eq!(all.matches("v0.10.0").count(), 1, "once: {all}");
        } else {
            assert!(!all.contains("v0.10.0"), "{all}");
        }
    }
}

/// `separate_stems` is served in `edit`, and the server never fetches its
/// model: with none downloaded in edytlab (and no runtime) the call is a tool
/// error that tells the user where the model comes from. Nothing is written
/// to the project's audio folders.
#[test]
fn separate_stems_without_a_model_is_a_tool_error_and_downloads_nothing() {
    let dir = project();
    let mut client = server(dir.path(), None);
    assert!(client
        .list_tools()
        .expect("tools/list")
        .iter()
        .any(|t| t.name == "separate_stems"));
    let before = std::fs::read_to_string(dir.path().join(".audiograph/head")).ok();
    let out = client
        .call_tool("separate_stems", json!({ "track": 0 }))
        .expect("answered");
    assert_eq!(out["isError"], json!(true), "{out}");
    let text = text_of(&out);
    assert!(
        text.contains("Settings → Account") || text.contains("ONNX Runtime"),
        "the error says where the model and runtime come from: {text}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".audiograph/head")).ok(),
        before,
        "a failed call appends no node"
    );
}

#[test]
fn fork_node_and_name_node_are_edit_tools() {
    let dir = project();
    let mut client = server(dir.path(), None);
    let names: Vec<String> = client
        .list_tools()
        .expect("tools/list")
        .into_iter()
        .map(|t| t.name)
        .collect();
    for want in ["fork_node", "name_node"] {
        assert!(names.iter().any(|n| n == want), "{want}");
    }
}
