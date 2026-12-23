//! Every workspace the server hands out under a data root has a confined agent (ADR 0013 §7,
//! #1191): the web's tools only, and tool paths that land only in that user's own project.
//! The two users here share one process, as they do on the server.

mod support;

use std::path::Path;

use serde_json::{json, Value};
use tools::{ToolContext, ToolResult};
use web_server::registry::{DataRoot, Limits};
use web_server::WorkspaceRegistry;

fn registry(root: &Path) -> WorkspaceRegistry {
    support::confine_reads_if_asked();
    let limits = Limits {
        max_workspaces_per_process: 4,
        ..Limits::default()
    };
    WorkspaceRegistry::new(limits, Some(DataRoot::new(root)))
}

/// Opens `dir` as `user`'s project and runs `load` of `path` with the workspace's own
/// dispatcher, as the agent's turn would.
fn load_as(reg: &WorkspaceRegistry, user: &str, dir: &Path, path: &str) -> ToolResult {
    std::fs::create_dir_all(dir).unwrap();
    let lease = reg
        .open(user, dir, |ws| {
            app_core::open_project::open_project_with(ws, dir.to_path_buf(), |_, _| {}).map(drop)
        })
        .expect("room")
        .expect("opened");
    let ws = lease.workspace();
    let store = ws.store_handle().expect("a project is open");
    let mut store = store.lock().unwrap();
    let dispatcher = ws.dispatcher.lock().unwrap();
    let mut clipboard = None;
    let mut ctx = ToolContext {
        store: &mut store,
        user_message: "",
        clipboard: &mut clipboard,
        allowed_tools: None,
    };
    dispatcher
        .invoke("load", json!({ "path": path }), &mut ctx)
        .expect("admitted")
}

fn refused(r: ToolResult) -> String {
    match r {
        ToolResult::Error(m) => m,
        ToolResult::Ok(v) => panic!("expected a refusal, got Ok({v})"),
    }
}

fn allowed(r: ToolResult) -> Value {
    match r {
        ToolResult::Ok(v) => v,
        ToolResult::Error(m) => panic!("expected Ok, got Error({m})"),
    }
}

#[test]
fn every_leased_workspace_keeps_only_the_webs_tools() {
    let root = tempfile::tempdir().unwrap();
    let reg = registry(root.path());
    for user in ["dana", "erin"] {
        let lease = reg.lease(user).expect("lease");
        let mut kept = lease.workspace().all_tool_names();
        kept.sort();
        let mut web: Vec<String> = tools::tiers::web().into_iter().map(String::from).collect();
        web.sort();
        assert_eq!(kept, web, "{user}");
        assert!(lease
            .workspace()
            .dispatcher
            .lock()
            .unwrap()
            .guard()
            .is_some());
        assert!(root.path().join("u").join(user).join("p").is_dir());
    }
}

#[test]
fn a_user_reads_their_own_project_and_never_another_users() {
    let root = tempfile::tempdir().unwrap();
    let reg = registry(root.path());
    let dana = root.path().join("u/dana/p/podcast");
    let erin = root.path().join("u/erin/p/mix");
    std::fs::create_dir_all(&dana).unwrap();
    std::fs::create_dir_all(&erin).unwrap();
    support::write_wav(&dana.join("take.wav"));
    support::write_wav(&erin.join("secret.wav"));
    let erins = erin.join("secret.wav").to_string_lossy().into_owned();

    allowed(load_as(&reg, "dana", &dana, "take.wav"));
    let why = refused(load_as(&reg, "dana", &dana, &erins));
    assert!(why.contains("outside the project"), "{why}");
    refused(load_as(
        &reg,
        "dana",
        &dana,
        "../../../erin/p/mix/secret.wav",
    ));

    // Erin's own workspace, in the same process, reads her file.
    allowed(load_as(&reg, "erin", &erin, "secret.wav"));
}

#[test]
fn a_project_outside_the_users_projects_folder_gets_no_file() {
    let root = tempfile::tempdir().unwrap();
    let reg = registry(root.path());
    // The user's config folder, opened as a project: settings and keys are
    // there, so no tool may read them as project files.
    let cfg = root.path().join("u/dana/cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    support::write_wav(&cfg.join("private.wav"));
    let why = refused(load_as(&reg, "dana", &cfg, "private.wav"));
    assert!(why.contains("not in your folder"), "{why}");
}

#[cfg(unix)]
#[test]
fn the_projects_folder_is_private_to_the_server() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let reg = registry(root.path());
    let _lease = reg.lease("dana").expect("lease");
    for dir in ["u", "u/dana", "u/dana/p"] {
        let mode = std::fs::metadata(root.path().join(dir))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "{dir}");
    }
}

/// Whatever a server saves, it can open again (#1367): a file the agent loads
/// from the project's own `exports/` is imported into the store, so the open's
/// check (`projects::foreign_clips`) finds nothing to refuse.
#[test]
fn a_load_from_the_projects_exports_still_opens() {
    let root = tempfile::tempdir().unwrap();
    let reg = registry(root.path());
    let dana = root.path().join("u/dana/p/podcast");
    std::fs::create_dir_all(dana.join("exports")).unwrap();
    support::write_wav(&dana.join("exports/mix.wav"));

    tools::with_project_limits(|| allowed(load_as(&reg, "dana", &dana, "exports/mix.wav")));

    let lease = reg
        .open("dana", &dana, |ws| {
            app_core::open_project::open_project_with(ws, dana.clone(), |_, _| {}).map(drop)
        })
        .expect("room")
        .expect("opened");
    let store = lease.workspace().store_handle().expect("a project is open");
    let nodes = store.lock().unwrap().list_nodes().unwrap();
    assert!(!nodes.is_empty());
    let foreign = web_server::projects::foreign_clips(&dana, &nodes);
    assert!(foreign.is_empty(), "the open would refuse: {foreign:?}");
}
