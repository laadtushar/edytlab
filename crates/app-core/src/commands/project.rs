//! Opening, saving and describing the project: `open_project`, its metadata,
//! view state, head trail, Save As and the recent list.

use std::path::{Path, PathBuf};

use crate::error::{edytlab_home, CommandError};
use crate::host::{grant_project_read, Host};
use crate::open_project;
use crate::project::{CopyReport, ProjectMeta, RecentProject, ViewState};
use crate::state::Workspace;
use crate::support::{sweep_orphaned_audio_listed, ProjectInfo};

/// The folder whose `recents.json` lists this workspace's projects.
///
/// Today that is the process's edytlab home, as `open_project_with` also
/// writes it on every open. A workspace with a config folder of its own
/// (the server's per-user one) points this, and that write, at it; until
/// then every caller of the list reads it through here, so the change is
/// in one place.
fn recents_dir(_ws: &Workspace) -> PathBuf {
    edytlab_home()
}

/// Open the project at `path` (created if it has none), let the window read
/// it, and rebuild the agent on its store.
///
/// After the store is replaced the agent may now be buildable (if an API key
/// was already cached), so it is rebuilt, but never by waiting for a turn to
/// end (#498).
pub fn open_project(
    ws: &Workspace,
    host: &dyn Host,
    path: String,
) -> Result<ProjectInfo, CommandError> {
    let project_path = PathBuf::from(&path);
    let info =
        open_project::open_project_with(ws, project_path.clone(), sweep_orphaned_audio_listed)?;
    grant_project_read(host, &project_path);
    crate::agent_settings::reapply_soon(ws);
    Ok(info)
}

/// Metadata for the open project: its name, when it was created, notes.
pub fn get_project_meta(ws: &Workspace, _host: &dyn Host) -> Result<ProjectMeta, CommandError> {
    let dir = open_project::project_dir(ws)?;
    Ok(crate::project::read_meta(&dir))
}

/// Rename the open project and set its tags. The name is the project's own:
/// a folder path is not a name, which is the gap #156 describes.
///
/// Each `None` means "leave this one alone", which is what `notes` has always
/// meant here: a caller editing the name should not have to resend the tag
/// defaults to avoid clearing them.
pub fn set_project_meta(
    ws: &Workspace,
    _host: &dyn Host,
    name: String,
    notes: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    year: Option<String>,
) -> Result<ProjectMeta, CommandError> {
    let dir = open_project::project_dir(ws)?;
    if name.trim().is_empty() {
        return Err(CommandError::InvalidPath(
            "a project name cannot be empty".into(),
        ));
    }
    let mut meta = crate::project::read_meta(&dir);
    meta.name = name.trim().to_string();
    if let Some(n) = notes {
        meta.notes = n;
    }
    if let Some(v) = artist {
        meta.artist = v.trim().to_string();
    }
    if let Some(v) = album {
        meta.album = v.trim().to_string();
    }
    if let Some(v) = year {
        meta.year = v.trim().to_string();
    }
    crate::project::write_meta(&dir, &meta)?;
    // Keep the recents row in step, or the list shows the old name
    // until the project is next opened.
    let _ = crate::project::push_recent(
        &recents_dir(ws),
        RecentProject {
            path: dir.to_string_lossy().to_string(),
            name: meta.name.clone(),
            last_opened_at: meta.last_opened_at.clone(),
        },
    );
    Ok(meta)
}

/// Where the user was: head, zoom, selection, playhead.
pub fn get_view_state(ws: &Workspace, _host: &dyn Host) -> Result<ViewState, CommandError> {
    let dir = open_project::project_dir(ws)?;
    Ok(crate::project::read_view(&dir))
}

/// Remember where the user is, so reopening resumes rather than
/// restarts. Disposable by design: losing it costs a scroll.
pub fn save_view_state(
    ws: &Workspace,
    _host: &dyn Host,
    view: ViewState,
) -> Result<(), CommandError> {
    let dir = open_project::project_dir(ws)?;
    crate::project::write_view(&dir, &view)?;
    Ok(())
}

/// The path the user took through the history, as it was last saved with
/// the project (#453).
///
/// The frontend reads it as a project opens and hands undo and redo the
/// steps in it, so that after a restart undo retraces what the user did
/// instead of falling back on each node's first parent (#398). Never an
/// error because of the file: none, an unreadable one and one naming nodes
/// the project no longer has all answer with a shorter, or empty, trail
/// (see `session::trail`).
pub fn get_head_trail(
    ws: &Workspace,
    _host: &dyn Host,
) -> Result<session::trail::HeadTrail, CommandError> {
    open_project::trail(ws)
}

/// Keep the path the user has taken with the project, replacing the last.
///
/// A trail that does not belong to the open project (its head is not one of
/// its nodes: a save sent for the project that was just left) is dropped
/// and answered as success; see `session::trail::write_trail`.
pub fn save_head_trail(
    ws: &Workspace,
    _host: &dyn Host,
    trail: session::trail::HeadTrail,
) -> Result<(), CommandError> {
    let dir = open_project::project_dir(ws)?;
    session::trail::write_trail(&dir, &trail)?;
    Ok(())
}

/// Copy the open project to `dest` and continue in the copy.
///
/// Save As, in the sense a DAW means it: the work carries on in the new
/// place, and the original is left as it was. That is only honest because
/// a project folder now contains its own audio (#156) — before the storage
/// layout moved, a copy would have been a history pointing at files
/// somewhere else.
///
/// The copy is a snapshot of the head at the moment of the click (#571):
/// that head, the history behind it and the audio they play, whatever the
/// agent commits while the copy is made. An edit that holds the store when
/// Save As is clicked finishes first and is in the copy; one still running
/// off the store's lock, and anything after, is not. The store's lock is
/// held only while the history is copied, and the audio is copied with it
/// free, so the window and the agent are not held up by a large project
/// (see `project::copy_project`, which also says what is checked before
/// the copy is answered). The caches (`.audiograph/previews/` and
/// `auditions/`) are left behind and counted in the report, since they
/// rebuild (#576).
///
/// The copy's nodes still name the original's files, which are still there
/// when the copy opens. The copy reads, plays and keeps its own files of
/// the same names all the same (`session::relocate`, #612), in
/// `.audiograph/derived/`, `clipboard/` and `generated/`, so its open sweep
/// leaves its audio alone and deleting the original afterwards costs it
/// none of that audio. A take loaded in place from inside the original's
/// folder is copied too, but the copy goes on naming the original's.
///
/// `dest` must be absolute and not the open project; it may exist only if it
/// is empty (`project::copy_project`).
pub fn save_project_as(
    ws: &Workspace,
    host: &dyn Host,
    dest: String,
) -> Result<CopyReport, CommandError> {
    let dest_path = PathBuf::from(&dest);
    let report = open_project::save_as(ws, dest_path.clone())?;
    grant_project_read(host, &dest_path);
    // The agent holds the store it was built with, so left alone it would
    // go on editing the project this one just left (#506). Rebuild it as
    // `open_project` does, and for the same reason never wait for a turn to
    // end to do it: Save As is in the session's line (#498).
    crate::agent_settings::reapply_soon(ws);
    Ok(report)
}

/// Projects this workspace has opened, most recent first.
///
/// Entries whose folder is gone are dropped on read: a recents list
/// full of dead rows is worse than a short one.
pub fn list_recent_projects(
    ws: &Workspace,
    _host: &dyn Host,
) -> Result<Vec<RecentProject>, CommandError> {
    let dir = recents_dir(ws);
    let all = crate::project::read_recents(&dir);
    let (live, dead): (Vec<_>, Vec<_>) = all.into_iter().partition(|r| Path::new(&r.path).is_dir());
    // Rewrite so the pruning sticks rather than repeating every time the
    // list is shown.
    for gone in &dead {
        let _ = crate::project::forget_recent(&dir, &gone.path);
    }
    Ok(live)
}

/// Remove a project from the list without touching the project itself.
pub fn forget_recent_project(
    ws: &Workspace,
    _host: &dyn Host,
    path: String,
) -> Result<Vec<RecentProject>, CommandError> {
    Ok(crate::project::forget_recent(&recents_dir(ws), &path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::{Call, CollectingHost};
    use crate::registry::{call, CallError};
    use serde_json::json;
    use std::sync::Arc;

    /// Opening grants the window the project folder, as the desktop did.
    #[test]
    fn opening_grants_the_project_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::new();
        let host = CollectingHost::default();
        let info = open_project(&ws, &host, tmp.path().to_string_lossy().into()).unwrap();
        assert_eq!(info.path, tmp.path().to_str().unwrap());
        assert!(
            host.calls()
                .iter()
                .any(|c| matches!(c, Call::GrantDir(d) if d == tmp.path())),
            "{:?}",
            host.calls()
        );
    }

    /// The project commands answer through the registry with the arguments
    /// Tauri sends.
    #[tokio::test]
    async fn the_registry_reaches_the_project_bodies_as_tauri_does() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::new();
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let run = |name: &'static str, args: serde_json::Value| {
            call(name, ws.clone(), Arc::clone(&host), args)
        };

        let err = run("get_project_meta", serde_json::Value::Null)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CallError::Failed(CommandError::NoSession)),
            "{err:?}"
        );

        run("open_project", json!({ "path": tmp.path() }))
            .await
            .expect("open_project");
        let meta = run(
            "set_project_meta",
            json!({ "name": " Song ", "artist": "Me" }),
        )
        .await
        .expect("set_project_meta");
        assert_eq!(meta["name"], json!("Song"));
        assert_eq!(meta["artist"], json!("Me"));
        assert_eq!(
            run("get_project_meta", serde_json::Value::Null)
                .await
                .unwrap()["name"],
            json!("Song")
        );
        let empty = run("set_project_meta", json!({ "name": "  " }))
            .await
            .unwrap_err();
        assert!(
            matches!(empty, CallError::Failed(CommandError::InvalidPath(_))),
            "{empty:?}"
        );

        let view = run("get_view_state", serde_json::Value::Null)
            .await
            .unwrap();
        run("save_view_state", json!({ "view": view }))
            .await
            .expect("save_view_state");
        let trail = run("get_head_trail", serde_json::Value::Null)
            .await
            .unwrap();
        run("save_head_trail", json!({ "trail": trail }))
            .await
            .expect("save_head_trail");

        let copy = tmp.path().join("copy");
        run("save_project_as", json!({ "dest": copy }))
            .await
            .expect("save_project_as");
        assert_eq!(
            open_project::project_dir(&ws).unwrap(),
            copy,
            "Save As continues in the copy"
        );
    }
}
