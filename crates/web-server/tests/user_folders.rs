//! Each user's workspace keeps what the desktop keeps in `~/.edytlab` in the
//! user's own folder (ADR 0013 §4), so one user never sees another's
//! memory, skills, settings or recent projects.

mod support;

use std::path::Path;
use std::sync::atomic::Ordering;

use web_server::registry::{DataRoot, Lease, Limits};
use web_server::WorkspaceRegistry;

const BUNDLED_SKILL: &str = "---\nname: bundled-guide\ndescription: A skill the app ships\n\
                             trigger: always\nenabled: true\n---\n\nShipped.\n";
const OWN_SKILL: &str = "---\nname: dana-only\ndescription: A skill dana wrote\n\
                         trigger: always\nenabled: true\n---\n\nMine.\n";

fn registry(root: &Path, bundled: &Path) -> WorkspaceRegistry {
    let limits = Limits {
        max_workspaces_per_process: 2,
        ..Limits::default()
    };
    WorkspaceRegistry::new(limits, Some(DataRoot::new(root))).with_bundled_skills(bundled.into())
}

fn open(reg: &WorkspaceRegistry, user: &str, dir: &Path) -> Lease {
    reg.open(user, dir, |ws| {
        app_core::open_project::open_project_with(ws, dir.to_path_buf(), |_, _| {}).map(drop)
    })
    .expect("room")
    .expect("open")
}

fn skill_names(lease: &Lease) -> Vec<String> {
    let lib = lease.workspace().skills_handle();
    let lib = lib.lock().expect("skills");
    let mut names: Vec<String> = lib.skills().iter().map(|s| s.name.clone()).collect();
    names.sort();
    names
}

fn global_memory(lease: &Lease) -> String {
    lease
        .workspace()
        .memory_handle()
        .expect("memory installed")
        .read(memory::Scope::Global)
        .expect("read")
}

#[test]
fn two_users_never_see_each_others_memory_skills_settings_or_recents() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundled = tempfile::tempdir().expect("tempdir");
    std::fs::write(bundled.path().join("bundled-guide.md"), BUNDLED_SKILL).expect("write");
    let project = support::project();
    let reg = registry(root.path(), bundled.path());

    let dana = open(&reg, "dana", project.path());
    let ws = dana.workspace();
    ws.memory_handle()
        .expect("memory installed")
        .write(memory::Scope::Global, "dana prefers -16 LUFS")
        .expect("write memory");
    ws.save_plan_first(true).expect("save setting");
    let skills_dir = ws.skills_dir.lock().expect("skills_dir").clone();
    std::fs::write(skills_dir.join("dana-only.md"), OWN_SKILL).expect("write skill");
    ws.reload_skills_from_disk().expect("reload");

    let eve = reg.lease("eve").expect("lease");
    let cfg = |user: &str| root.path().join("u").join(user).join("cfg");
    assert_eq!(dana.workspace().config_dir(), cfg("dana"));
    assert_eq!(eve.workspace().config_dir(), cfg("eve"));
    for path in [
        eve.workspace().skills_dir.lock().expect("lock").clone(),
        eve.workspace()
            .agent_profiles_dir
            .lock()
            .expect("lock")
            .clone(),
        eve.workspace().settings_path.lock().expect("lock").clone(),
        eve.workspace()
            .mcp_config_path
            .lock()
            .expect("lock")
            .clone(),
    ] {
        assert!(path.starts_with(cfg("eve")), "{} is eve's", path.display());
    }

    assert_eq!(global_memory(&dana), "dana prefers -16 LUFS");
    assert_eq!(global_memory(&eve), "", "eve sees none of dana's memory");
    assert!(dana.workspace().plan_first.load(Ordering::SeqCst));
    assert!(!eve.workspace().plan_first.load(Ordering::SeqCst));
    assert_eq!(skill_names(&dana), ["bundled-guide", "dana-only"]);
    assert_eq!(
        skill_names(&eve),
        ["bundled-guide"],
        "eve gets the bundled skills in a folder of eve's own, not dana's"
    );
    let recents =
        |lease: &Lease| app_core::project::read_recents_in(&lease.workspace().config_dir());
    let opened = project.path().to_string_lossy().to_string();
    assert_eq!(
        recents(&dana)
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>(),
        [opened]
    );
    assert!(recents(&eve).is_empty(), "eve sees none of dana's projects");
}

#[test]
fn a_users_folder_outlives_their_workspace() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundled = tempfile::tempdir().expect("tempdir");
    let reg = registry(root.path(), bundled.path());
    let dana = reg.lease("dana").expect("lease");
    dana.workspace()
        .memory_handle()
        .expect("memory installed")
        .write(memory::Scope::Global, "kept")
        .expect("write");
    dana.workspace().save_plan_first(true).expect("save");
    drop(dana);
    let limits = reg.limits().clone();
    drop(reg);

    let again = WorkspaceRegistry::new(limits, Some(DataRoot::new(root.path())));
    let dana = again.lease("dana").expect("lease");
    assert_eq!(global_memory(&dana), "kept");
    assert!(dana.workspace().plan_first.load(Ordering::SeqCst));
}

/// Renaming a project keeps the renaming user's own recents row in step, in
/// that user's config folder; the other user's list and the server's own
/// `~/.edytlab` are not written (#1183). `set_project_meta` is served on the
/// web, so before this it wrote every user's project name and server path
/// into the one recents file in the server's home.
#[test]
fn a_rename_updates_only_the_renaming_users_recents() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundled = tempfile::tempdir().expect("tempdir");
    let (dana_project, eve_project) = (support::project(), support::project());
    let reg = registry(root.path(), bundled.path());
    let dana = open(&reg, "dana", dana_project.path());
    let eve = open(&reg, "eve", eve_project.path());

    let host = app_core::host::test_support::CollectingHost::default();
    app_core::commands::project::set_project_meta(
        dana.workspace(),
        &host,
        "Dana's mix".into(),
        None,
        None,
        None,
        None,
    )
    .expect("rename");

    let rows = |lease: &Lease| {
        app_core::project::read_recents_in(&lease.workspace().config_dir())
            .into_iter()
            .map(|r| (r.path, r.name))
            .collect::<Vec<_>>()
    };
    let path = |dir: &tempfile::TempDir| dir.path().to_string_lossy().to_string();
    assert_eq!(
        rows(&dana),
        [(path(&dana_project), "Dana's mix".to_owned())],
        "dana's own list shows the new name"
    );
    let eve_rows = rows(&eve);
    assert_eq!(eve_rows.len(), 1, "{eve_rows:?}");
    assert_eq!(
        eve_rows[0].0,
        path(&eve_project),
        "eve's list holds only eve's project"
    );
    assert_ne!(eve_rows[0].1, "Dana's mix");
}
