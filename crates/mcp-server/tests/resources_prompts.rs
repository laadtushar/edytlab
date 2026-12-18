//! ADR 0010, stage 4: resources and prompts, over stdio against the real
//! binary. The skills folder is a temp folder standing in for the home
//! folder's `.edytlab/skills/` (the binary reads `HOME`/`USERPROFILE`).

mod support;

use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;

use rmcp::{
    model::{
        CallToolRequestParams, ContentBlock, GetPromptRequestParams, ReadResourceRequestParams,
        ResourceContents,
    },
    service::{ClientLifecycleMode, ClientServiceExt, RunningService},
    transport::{ConfigureCommandExt, TokioChildProcess},
    ClientHandler, RoleClient,
};
use serde_json::json;
use tools::{Shared, ToolDispatcher, ToolResult};

const BIN: &str = env!("CARGO_BIN_EXE_edytlab-mcp");

/// The 12 skills the app bundles: the test folder holds copies, as the
/// window's first launch leaves it.
const BUNDLED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/desktop/src-tauri/resources/skills"
);

#[derive(Clone, Default)]
struct Probe;
impl ClientHandler for Probe {}

type Client = RunningService<RoleClient, Probe>;

/// The fixture tone plus a bus, a marker and a region and a labelled node, so
/// every resource has something to say.
fn rich_project(dir: &Path) {
    support::fixture_project(dir);
    let store = Mutex::new(session::Store::open(dir).expect("open"));
    let dispatcher = Mutex::new(ToolDispatcher::default_dispatcher());
    let engine = Mutex::new(audio_engine::Engine::new());
    let clipboard = Mutex::new(None);
    for (tool, args) in [
        ("create_bus", json!({ "name": "Reverb" })),
        (
            "add_markers",
            json!({ "markers": [
                { "name": "verse", "time": 0.25 },
                { "name": "hook", "start": 0.5, "end": 0.75 }
            ] }),
        ),
    ] {
        let done = Shared {
            dispatcher: &dispatcher,
            store: &store,
            engine: &engine,
            clipboard: &clipboard,
        }
        .dispatch(tool, args, "", None);
        match done.result.expect("dispatches") {
            ToolResult::Ok(_) => {}
            ToolResult::Error(why) => panic!("{tool}: {why}"),
        }
    }
}

async fn connect(project: &Path, mode: &str, home: &Path) -> Client {
    // Windows resolves the per-user data folder (where `edit` keeps its lock)
    // from `%USERPROFILE%\AppData\Local` and refuses one that does not exist,
    // so the stand-in home needs it, as a real profile has it.
    std::fs::create_dir_all(home.join("AppData").join("Local")).expect("local app data");
    let transport = TokioChildProcess::new(tokio::process::Command::new(BIN).configure(|cmd| {
        cmd.args(["--project", &project.to_string_lossy(), "--mode", mode])
            .env("HOME", home)
            .env("USERPROFILE", home)
            .stderr(Stdio::null());
    }))
    .expect("spawn edytlab-mcp");
    Probe
        .serve_with_lifecycle(
            transport,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![rmcp::model::ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("connect")
}

async fn read(client: &Client, uri: &str) -> String {
    let result = client
        .read_resource(ReadResourceRequestParams::new(uri))
        .await
        .unwrap_or_else(|e| panic!("read {uri}: {e}"));
    assert_eq!(result.contents.len(), 1);
    match &result.contents[0] {
        ResourceContents::TextResourceContents { uri: got, text, .. } => {
            assert_eq!(got, uri);
            text.clone()
        }
        other => panic!("not text: {other:?}"),
    }
}

async fn session_text(client: &Client, what: &str) -> String {
    let mut call = CallToolRequestParams::new("list_session");
    call.arguments = json!({ "what": what }).as_object().cloned();
    let result = client.call_tool(call).await.expect("list_session");
    let ContentBlock::Text(block) = &result.content[0] else {
        panic!("not text: {result:?}")
    };
    let value: serde_json::Value = serde_json::from_str(&block.text).expect("json");
    value["text"].as_str().expect("text").to_string()
}

/// `~/.edytlab/skills/` under a fresh home, with the bundled skills in it.
fn home_with_skills() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let skills = home.path().join(".edytlab").join("skills");
    std::fs::create_dir_all(&skills).expect("skills dir");
    for entry in std::fs::read_dir(BUNDLED).expect("bundled skills") {
        let path = entry.expect("entry").path();
        if path.extension().is_some_and(|e| e == "md") {
            std::fs::copy(&path, skills.join(path.file_name().expect("name"))).expect("copy");
        }
    }
    home
}

#[tokio::test(flavor = "multi_thread")]
async fn the_four_resources_are_listed_and_read_in_every_mode() {
    let project = tempfile::tempdir().expect("project");
    rich_project(project.path());
    let home = tempfile::tempdir().expect("home");
    for mode in ["read", "edit", "full"] {
        let client = connect(project.path(), mode, home.path()).await;
        assert!(
            client
                .peer_info()
                .expect("peer info")
                .capabilities
                .resources
                .is_some(),
            "{mode}: resources capability"
        );
        let listed = client.list_all_resources().await.expect("resources/list");
        let uris: Vec<&str> = listed.iter().map(|r| r.uri.as_str()).collect();
        assert_eq!(
            uris,
            [
                "edytlab://project/tracks",
                "edytlab://project/buses",
                "edytlab://project/markers",
                "edytlab://project/history"
            ],
            "{mode}"
        );

        // The three lists are the lines `list_session` pages.
        for what in ["tracks", "buses", "markers"] {
            let resource = read(&client, &format!("edytlab://project/{what}")).await;
            assert_eq!(resource, session_text(&client, what).await, "{mode} {what}");
            assert!(!resource.is_empty(), "{mode} {what} has a line");
        }
        let tracks = read(&client, "edytlab://project/tracks").await;
        assert!(tracks.starts_with("- 0 "), "{tracks}");
        let buses = read(&client, "edytlab://project/buses").await;
        assert!(buses.contains("Reverb"), "{buses}");
        let markers = read(&client, "edytlab://project/markers").await;
        assert!(markers.contains("verse @ 0.25s"), "{markers}");
        assert!(markers.contains("hook @ 0.50s-0.75s"), "{markers}");

        // The history: every node once, parents named, the head marked once.
        let history = read(&client, "edytlab://project/history").await;
        let lines: Vec<&str> = history.lines().collect();
        assert_eq!(lines.len(), 3, "tone, bus, markers: {history}");
        assert!(lines[0].contains("parent none"), "{history}");
        assert!(lines[1].contains(&lines[0][2..66]), "parent of the second");
        assert_eq!(history.matches("(head)").count(), 1, "{history}");
        assert!(lines[2].ends_with("(head)"), "{history}");
        client.cancel().await.expect("close");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_resource_is_a_protocol_error() {
    let project = tempfile::tempdir().expect("project");
    support::fixture_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let client = connect(project.path(), "read", home.path()).await;
    for uri in ["edytlab://project/nothing", "file:///etc/passwd", ""] {
        let denied = client
            .read_resource(ReadResourceRequestParams::new(uri))
            .await;
        assert!(denied.is_err(), "{uri}: {denied:?}");
    }
    client.cancel().await.expect("close");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_project_has_empty_resources() {
    let project = tempfile::tempdir().expect("project");
    let home = tempfile::tempdir().expect("home");
    let client = connect(project.path(), "read", home.path()).await;
    for what in ["tracks", "buses", "markers", "history"] {
        assert_eq!(
            read(&client, &format!("edytlab://project/{what}")).await,
            ""
        );
    }
    client.cancel().await.expect("close");
}

/// The text of a skill file after its frontmatter.
fn body_of(file: &str) -> String {
    // A Windows checkout writes the bundled skills with CRLF endings.
    let file = file.replace("\r\n", "\n");
    let rest = file.strip_prefix("---\n").expect("frontmatter");
    let end = rest.find("\n---").expect("closing delimiter");
    rest[end + 4..].trim().to_string()
}

fn field(file: &str, key: &str) -> String {
    file.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}: ")))
        .unwrap_or_else(|| panic!("no {key}"))
        .trim()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompts_are_the_files_in_the_skills_folder() {
    let project = tempfile::tempdir().expect("project");
    support::fixture_project(project.path());
    let home = home_with_skills();
    let skills = home.path().join(".edytlab").join("skills");
    // The user's own skills: one more, one switched off, and the manifest the
    // app keeps there, which is not a skill.
    std::fs::write(
        skills.join("my-mix.md"),
        "---\nname: my-mix\ndescription: My own mix recipe\ntrigger: always\n---\n\nPull the bass down 3 dB.\n",
    )
    .expect("user skill");
    std::fs::write(
        skills.join("off.md"),
        "---\nname: off\ndescription: Switched off\ntrigger: always\nenabled: false\n---\n\nNever served.\n",
    )
    .expect("disabled skill");
    std::fs::write(skills.join(".bundled.json"), "{}").expect("manifest");

    let mut expected: Vec<(String, String)> = Vec::new();
    for entry in std::fs::read_dir(&skills).expect("dir") {
        let path = entry.expect("entry").path();
        if path.extension().is_some_and(|e| e == "md") {
            let file = std::fs::read_to_string(&path).expect("read");
            if field(&file, "name") != "off" {
                expected.push((field(&file, "name"), file));
            }
        }
    }
    expected.sort();
    assert_eq!(expected.len(), 13, "12 bundled and the user's own");

    for mode in ["read", "edit"] {
        let client = connect(project.path(), mode, home.path()).await;
        assert!(
            client
                .peer_info()
                .expect("peer info")
                .capabilities
                .prompts
                .is_some(),
            "{mode}: prompts capability"
        );
        let listed = client.list_all_prompts().await.expect("prompts/list");
        let names: Vec<&str> = listed.iter().map(|p| p.name.as_str()).collect();
        let want: Vec<&str> = expected.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, want, "{mode}");
        for (prompt, (name, file)) in listed.iter().zip(&expected) {
            assert_eq!(
                prompt.description.as_deref(),
                Some(field(file, "description").as_str()),
                "{name}"
            );
            let got = client
                .get_prompt(GetPromptRequestParams::new(name.clone()))
                .await
                .unwrap_or_else(|e| panic!("get {name}: {e}"));
            assert_eq!(got.messages.len(), 1, "{name}");
            let ContentBlock::Text(text) = &got.messages[0].content else {
                panic!("{name}: not text")
            };
            assert_eq!(
                text.text.replace("\r\n", "\n").trim(),
                body_of(file),
                "{name}"
            );
        }
        for unknown in ["off", "nothing", ".bundled"] {
            let denied = client
                .get_prompt(GetPromptRequestParams::new(unknown))
                .await;
            assert!(denied.is_err(), "{unknown}: {denied:?}");
        }
        client.cancel().await.expect("close");
    }

    // The folder is read at each request: an edit shows without a restart.
    let client = connect(project.path(), "read", home.path()).await;
    std::fs::remove_file(skills.join("my-mix.md")).expect("remove");
    let listed = client.list_all_prompts().await.expect("prompts/list");
    assert_eq!(listed.len(), 12);
    client.cancel().await.expect("close");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_skills_folder_means_no_prompts() {
    let project = tempfile::tempdir().expect("project");
    support::fixture_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let client = connect(project.path(), "read", home.path()).await;
    assert!(client.list_all_prompts().await.expect("list").is_empty());
    assert!(client
        .get_prompt(GetPromptRequestParams::new("podcast-cleanup"))
        .await
        .is_err());
    client.cancel().await.expect("close");
}
