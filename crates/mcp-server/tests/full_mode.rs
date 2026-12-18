//! ADR 0010, stage 3: the `full` tier. Exports go through the write resolver
//! and land only under `<project>/exports/` or an `--export-dir`; an `edit`
//! server still refuses them; `revert_to` and `compact_session` are served.

mod support;

use std::collections::HashMap;
use std::path::Path;

use mcp::StdioClient;
use mcp_server::tier::{EDIT, FULL, READ};
use mcp_server::{EdytlabServer, Mode};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_edytlab-mcp");

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    support::fixture_project(dir.path());
    dir
}

fn server(dir: &Path, mode: &str, extra: &[String]) -> StdioClient {
    let mut args = vec![
        "--project".to_string(),
        dir.to_string_lossy().into_owned(),
        "--mode".to_string(),
        mode.to_string(),
    ];
    args.extend(extra.iter().cloned());
    let mut client =
        StdioClient::spawn(BIN, &args, &HashMap::new(), |_| None).expect("spawn edytlab-mcp");
    client.initialize().expect("initialize");
    client
}

fn head_hex(dir: &Path) -> String {
    session::Store::open_read_only(dir)
        .expect("open")
        .head()
        .expect("a head")
        .to_hex()
}

fn text_of(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text in {result}"))
        .to_string()
}

fn ok(result: &Value) {
    assert_ne!(result["isError"], json!(true), "{}", text_of(result));
}

fn refused(result: &Value) -> String {
    assert_eq!(result["isError"], json!(true), "{result}");
    text_of(result)
}

#[test]
fn full_lists_read_edit_and_the_full_tier_and_marks_destructive_ones() {
    let dir = project();
    let server = EdytlabServer::new(Mode::Full, dir.path().to_path_buf(), &[], &[]).expect("full");
    let mut names: Vec<String> = server.tools().iter().map(|t| t.name.to_string()).collect();
    names.sort();
    let mut want: Vec<String> = READ
        .iter()
        .chain(EDIT.iter())
        .chain(FULL.iter())
        .map(|s| s.to_string())
        .collect();
    want.sort();
    assert_eq!(names, want);
    for tool in server.tools() {
        let hints = tool.annotations.as_ref().expect("annotations");
        let in_full = FULL.contains(&tool.name.as_ref());
        if READ.contains(&tool.name.as_ref()) {
            assert_eq!(hints.read_only_hint, Some(true), "{}", tool.name);
        } else {
            assert_eq!(hints.read_only_hint, Some(false), "{}", tool.name);
            assert_eq!(hints.destructive_hint, Some(in_full), "{}", tool.name);
        }
    }
    for gone in ["batch_apply", "apply_recipe", "transcribe"] {
        assert!(!names.iter().any(|n| n == gone), "{gone} is in no tier");
    }
}

#[test]
fn full_exports_inside_exports_and_refuses_everywhere_else() {
    let dir = project();
    let outside = tempfile::tempdir().expect("outside");
    let node = head_hex(dir.path());
    let mut client = server(dir.path(), "full", &[]);

    // Inside `exports/`: written, though the folder did not exist.
    let out = client
        .call_tool(
            "render_final",
            json!({ "node_id": node, "format": "wav", "out_path": "exports/mix.wav" }),
        )
        .expect("render_final");
    ok(&out);
    assert!(dir.path().join("exports/mix.wav").is_file());
    let recipe = client
        .call_tool("export_recipe", json!({ "out_path": "exports/chain.json" }))
        .expect("export_recipe");
    ok(&recipe);
    assert!(dir.path().join("exports/chain.json").is_file());

    // Everywhere else, however it is spelled: refused, and nothing written.
    let escape = outside.path().join("mix.wav");
    for (tool, bad) in [
        ("render_final", "mix.wav".to_string()),
        ("render_final", "exports/../mix.wav".to_string()),
        ("render_final", ".audiograph/mix.wav".to_string()),
        ("render_final", "derived/mix.wav".to_string()),
        ("render_final", escape.to_string_lossy().into_owned()),
        ("export_recipe", escape.to_string_lossy().into_owned()),
        ("export_recipe", "../chain.json".to_string()),
        ("export_transcript", escape.to_string_lossy().into_owned()),
    ] {
        let args = match tool {
            "render_final" => json!({ "node_id": node, "format": "wav", "out_path": bad }),
            _ => json!({ "out_path": bad }),
        };
        let why = refused(&client.call_tool(tool, args).expect("answered"));
        assert!(why.contains("exports/"), "{tool} {bad}: {why}");
    }
    assert!(!escape.exists());
    assert!(!dir.path().join("mix.wav").exists());
    assert!(!dir.path().join("chain.json").exists());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn export_multiple_writes_only_in_a_folder_under_exports() {
    let dir = project();
    let outside = tempfile::tempdir().expect("outside");
    let mut client = server(dir.path(), "full", &[]);
    let out = client
        .call_tool(
            "export_multiple",
            json!({ "track_indices": [0], "output_dir": "exports/stems" }),
        )
        .expect("export_multiple");
    ok(&out);
    assert_eq!(
        std::fs::read_dir(dir.path().join("exports/stems"))
            .expect("the folder was made")
            .count(),
        1
    );
    for bad in ["stems", "..", "exports/../stems", "derived/stems"] {
        let why = refused(
            &client
                .call_tool(
                    "export_multiple",
                    json!({ "track_indices": [0], "output_dir": bad }),
                )
                .expect("answered"),
        );
        assert!(why.contains("exports/"), "{bad}: {why}");
    }
    let abs = outside.path().to_string_lossy().into_owned();
    refused(
        &client
            .call_tool(
                "export_multiple",
                json!({ "track_indices": [0], "output_dir": abs }),
            )
            .expect("answered"),
    );
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    assert!(!dir.path().join("stems").exists());
}

#[test]
fn an_export_dir_is_a_second_place_to_write_and_the_server_says_so() {
    let dir = project();
    let out_dir = tempfile::tempdir().expect("export dir");
    let node = head_hex(dir.path());
    let flag = [
        "--export-dir".to_string(),
        out_dir.path().to_string_lossy().into_owned(),
    ];
    let mut client = server(dir.path(), "full", &flag);
    let target = out_dir.path().join("take.wav");
    let out = client
        .call_tool(
            "render_final",
            json!({ "node_id": node, "format": "wav", "out_path": target.to_string_lossy() }),
        )
        .expect("render_final");
    ok(&out);
    assert!(target.is_file());

    // `export_multiple` joins its folder to the project itself, so an
    // `--export-dir` elsewhere is not one it can use.
    let why = refused(
        &client
            .call_tool(
                "export_multiple",
                json!({ "track_indices": [0], "output_dir": out_dir.path().to_string_lossy() }),
            )
            .expect("answered"),
    );
    assert!(why.contains("inside the project"), "{why}");
}

#[test]
fn an_edit_server_still_refuses_the_full_tools() {
    let dir = project();
    let node = head_hex(dir.path());
    let mut client = server(dir.path(), "edit", &[]);
    for (name, args) in [
        (
            "render_final",
            json!({ "node_id": node, "format": "wav", "out_path": "exports/mix.wav" }),
        ),
        ("export_recipe", json!({ "out_path": "exports/chain.json" })),
        ("export_transcript", json!({ "out_path": "exports/t.srt" })),
        (
            "export_multiple",
            json!({ "track_indices": [0], "output_dir": "exports/stems" }),
        ),
        ("revert_to", json!({ "target": node })),
        ("compact_session", json!({})),
    ] {
        assert!(client.call_tool(name, args).is_err(), "{name}");
    }
    assert!(!dir.path().join("exports").exists());
}

#[test]
fn full_serves_revert_to_and_it_moves_the_head_back() {
    let dir = project();
    let before = head_hex(dir.path());
    let mut client = server(dir.path(), "full", &[]);
    ok(&client
        .call_tool(
            "generate_tone",
            json!({ "frequency_hz": 220.0, "duration_sec": 0.5, "amplitude": 0.25 }),
        )
        .expect("generate_tone"));
    let reverted = client
        .call_tool("revert_to", json!({ "target": before }))
        .expect("revert_to");
    ok(&reverted);
    drop(client);
    // Wait out the lock the way the other tests do: the process exits on EOF.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match session::Store::open_shared(dir.path()) {
            Ok(store) => {
                assert_eq!(store.lock().unwrap().head().unwrap().to_hex(), before);
                break;
            }
            Err(session::Error::OpenElsewhere { .. }) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => panic!("{e}"),
        }
    }
}
