//! Opening, saving and describing the project: `open_project`, its metadata, view state, head trail, Save As and the recent list.

use std::path::PathBuf;

use serde::Serialize;
use session::{SessionNode, Store};
use tauri::{AppHandle, Manager, Runtime, State};

use crate::open_project::open_project_with;
use crate::state::AppState;

use super::*;

/// Information about an opened project, returned by `open_project` to
/// the frontend.
///
/// Keep this serializable shape stable: the corresponding TypeScript
/// interface in `apps/desktop/src/lib/tauri-bridge.ts` is
/// hand-mirrored. The integration test
/// `tests/commands_mock.rs::open_project_via_ipc_returns_project_info`
/// pins the JSON layout (`{path, head}`) so accidental drift trips CI.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectInfo {
    /// Absolute path of the project directory, as a string (PathBuf
    /// would serialise to the same shape on Unix but Windows paths
    /// containing non-UTF8 bytes are rejected — Phase 1 only supports
    /// UTF-8 project paths).
    pub path: String,
    /// Hex-encoded session head, or `None` if the store is empty.
    pub head: Option<String>,
}

// ---------------------------------------------------------------------------
// open_project
// ---------------------------------------------------------------------------

/// Remove derived audio no node names, as a project opens (#98).
///
/// Every open runs it with the project's live store's lock held (see
/// [`open_project_with`]): no edit can be half-way through writing a file
/// that its node does not name yet. The one exception is the default project
/// at startup (`lib.rs`), swept before it is shared because no turn can
/// exist yet. Only orphans:
/// audio that older history still names stays, because a replay cannot
/// yet be trusted to rebuild it. A failure costs disk, not work, so it is
/// logged.
pub(crate) fn sweep_orphaned_audio(store: &Store) {
    log_orphan_sweep(tools::reclaim::sweep_orphans(store));
}

/// [`sweep_orphaned_audio`] for the nodes the open has listed from `store`
/// (it lists them once, for this and for the repair of a copy).
pub(crate) fn sweep_orphaned_audio_listed(store: &Store, nodes: &[SessionNode]) {
    log_orphan_sweep(tools::reclaim::sweep_orphans_listed(store, nodes));
}

fn log_orphan_sweep(swept: std::io::Result<tools::reclaim::SweepReport>) {
    match swept {
        Ok(r) if r.removed_files > 0 || r.removed_stale_staging > 0 => tracing::info!(
            removed = r.removed_files,
            freed_bytes = r.freed_bytes,
            stale_staging = r.removed_stale_staging,
            "removed derived audio no node names, and writers' day-old staging files"
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "orphaned-audio sweep failed"),
    }
}

/// Let the webview read a project's audio over the asset protocol (#334).
///
/// The asset scope used to be `**` — any file the user can read, which
/// is what an injection in the webview would have been able to read too.
/// It is now the app's own data directory (the default project lives
/// there) plus what the app grants as it goes: each project as it opens
/// (with its preview caches, where `render_preview` and `prepare_compare`
/// put what the transport plays) and the files `list_tracks` hands the
/// timeline.
/// A failed grant shows as audio that will not load, so it is logged.
///
/// `allow_directory(dir, true)` is not enough on Linux and macOS: Tauri
/// matches the asset scope with `require_literal_leading_dot` there, so
/// `dir/**` does not reach through `.audiograph`, and the previews the
/// transport plays and the auditions the chat plays live under it (#402).
/// The caches are therefore granted by name, which a literal `.`
/// satisfies; the rest of `.audiograph` stays out of reach. Their names
/// are `tools::preview_cache::CACHE_DIRS`, the list Save As leaves out of
/// a copy too (#576), so a new cache is granted by being added there.
pub(crate) fn allow_assets_in_dir<R: Runtime>(app: &AppHandle<R>, dir: &std::path::Path) {
    let scope = app.asset_protocol_scope();
    let caches =
        tools::preview_cache::CACHE_DIRS.map(|name| tools::PreviewCache::in_dir(dir, name));
    for allowed in std::iter::once(dir).chain(caches.iter().map(|c| c.dir())) {
        if let Err(e) = scope.allow_directory(allowed, true) {
            tracing::warn!(dir = %allowed.display(), error = %e, "could not allow a project in the asset scope");
        }
    }
}

/// One file the webview is about to load; see [`allow_assets_in_dir`].
pub(crate) fn allow_asset_file<R: Runtime>(app: &AppHandle<R>, file: &std::path::Path) {
    if let Err(e) = app.asset_protocol_scope().allow_file(file) {
        tracing::warn!(file = %file.display(), error = %e, "could not allow a file in the asset scope");
    }
}

#[tauri::command]
pub async fn open_project<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    path: String,
) -> CmdResult<ProjectInfo> {
    let project_path = PathBuf::from(&path);
    // Disk work (the store, the orphan sweep), so on the blocking pool.
    let info = {
        let project_path = project_path.clone();
        blocking(&state, move |state| {
            Ok(open_project_inner(state, project_path)?)
        })
        .await?
    };
    allow_assets_in_dir(&app, &project_path);
    // After the store is replaced we may now be able to construct the
    // agent (if an API key was already cached). Rebuild it, but never
    // wait for a turn to end to do it (#498).
    crate::agent_settings::reapply_soon(&state);
    Ok(info)
}

// ---------------------------------------------------------------------------
// project metadata, view state and recents (#156)
// ---------------------------------------------------------------------------

/// The project currently open, or an error naming what to do instead.
fn current_project_dir(state: &AppState) -> Result<PathBuf, CommandError> {
    crate::open_project::project_dir(state)
}

/// Metadata for the open project: its name, when it was created, notes.
#[tauri::command]
pub fn get_project_meta(state: State<'_, AppState>) -> CmdResult<crate::project::ProjectMeta> {
    let dir = current_project_dir(&state)?;
    Ok(crate::project::read_meta(&dir))
}

/// Rename the open project. The name is the project's own — a folder
/// path is not a name, which is the gap #156 describes.
#[tauri::command]
pub fn set_project_meta(
    state: State<'_, AppState>,
    name: String,
    notes: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    year: Option<String>,
) -> CmdResult<crate::project::ProjectMeta> {
    let dir = current_project_dir(&state)?;
    if name.trim().is_empty() {
        return Err(CommandError::InvalidPath("a project name cannot be empty".into()).into());
    }
    let mut meta = crate::project::read_meta(&dir);
    meta.name = name.trim().to_string();
    // Each `None` means "leave this one alone", which is what `notes`
    // has always meant here — a caller editing the name should not
    // have to resend the tag defaults to avoid clearing them.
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
    crate::project::write_meta(&dir, &meta).map_err(CommandError::from)?;
    // Keep the recents row in step, or the list shows the old name
    // until the project is next opened.
    let _ = crate::project::push_recent(
        &edytlab_home(),
        crate::project::RecentProject {
            path: dir.to_string_lossy().to_string(),
            name: meta.name.clone(),
            last_opened_at: meta.last_opened_at.clone(),
        },
    );
    Ok(meta)
}

/// Where the user was: head, zoom, selection, playhead.
#[tauri::command]
pub fn get_view_state(state: State<'_, AppState>) -> CmdResult<crate::project::ViewState> {
    let dir = current_project_dir(&state)?;
    Ok(crate::project::read_view(&dir))
}

/// Remember where the user is, so reopening resumes rather than
/// restarts. Disposable by design — losing it costs a scroll.
#[tauri::command]
pub fn save_view_state(
    state: State<'_, AppState>,
    view: crate::project::ViewState,
) -> CmdResult<()> {
    let dir = current_project_dir(&state)?;
    crate::project::write_view(&dir, &view).map_err(CommandError::from)?;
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
/// (see `session::trail`). On the blocking pool because it reads files,
/// and a few hundred of them: an `async` command that did so itself would
/// hold one of the runtime's few workers for the reads.
#[tauri::command]
pub async fn get_head_trail(state: State<'_, AppState>) -> CmdResult<session::trail::HeadTrail> {
    blocking(&state, |state| Ok(crate::open_project::trail(state)?)).await
}

/// Keep the path the user has taken with the project, replacing the last.
///
/// Called after every head move, without waiting for the answer, and
/// never from inside the session's line of edits (`useSession`):
/// it writes a file and fsyncs it, and an edit must not wait on that. A
/// trail that does not belong to the open project (its head is not one of
/// its nodes: a save sent for the project that was just left) is dropped
/// and answered as success; see `session::trail::write_trail`.
#[tauri::command]
pub async fn save_head_trail(
    state: State<'_, AppState>,
    trail: session::trail::HeadTrail,
) -> CmdResult<()> {
    blocking(&state, move |state| {
        let dir = current_project_dir(state)?;
        session::trail::write_trail(&dir, &trail).map_err(CommandError::from)?;
        Ok(())
    })
    .await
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
#[tauri::command]
pub async fn save_project_as<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    dest: String,
) -> CmdResult<crate::project::CopyReport> {
    let dest_path = PathBuf::from(&dest);
    // The copy can be gigabytes, and it waits on the store's lock: on the
    // blocking pool, not a worker. The checks of `dest` are in
    // `open_project::save_as`, which then continues in the copy.
    let report = {
        let dest_path = dest_path.clone();
        blocking(&state, move |state| {
            Ok(crate::open_project::save_as(state, dest_path)?)
        })
        .await?
    };
    allow_assets_in_dir(&app, &dest_path);
    // The agent holds the store it was built with, so left alone it would
    // go on editing the project this one just left (#506). Rebuild it as
    // `open_project` does, and for the same reason never wait for a turn to
    // end to do it: Save As is in the session's line (#498).
    crate::agent_settings::reapply_soon(&state);
    Ok(report)
}

/// Projects this machine has opened, most recent first.
///
/// Entries whose folder is gone are dropped on read: a recents list
/// full of dead rows is worse than a short one.
#[tauri::command]
pub fn list_recent_projects() -> CmdResult<Vec<crate::project::RecentProject>> {
    let home = edytlab_home();
    let all = crate::project::read_recents(&home);
    let live: Vec<_> = all
        .iter()
        .filter(|r| std::path::Path::new(&r.path).is_dir())
        .cloned()
        .collect();
    if live.len() != all.len() {
        // Rewrite so the pruning sticks rather than repeating every
        // time the list is shown.
        for dead in all
            .iter()
            .filter(|r| !std::path::Path::new(&r.path).is_dir())
        {
            let _ = crate::project::forget_recent(&home, &dead.path);
        }
    }
    Ok(live)
}

/// Remove a project from the list without touching the project itself.
#[tauri::command]
pub fn forget_recent_project(path: String) -> CmdResult<Vec<crate::project::RecentProject>> {
    crate::project::forget_recent(&edytlab_home(), &path).map_err(|e| CommandError::Io(e).into())
}

fn open_project_inner(state: &AppState, path: PathBuf) -> Result<ProjectInfo, CommandError> {
    open_project_with(state, path, sweep_orphaned_audio_listed)
}

#[cfg(test)]
pub(crate) fn open_project_for_test(
    state: &AppState,
    path: &std::path::Path,
) -> Result<ProjectInfo, CommandError> {
    open_project_inner(state, path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::test_support::empty_session_state;
    use super::*;
    use crate::open_project::release_replaced_project;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn open_project_creates_store_and_sets_dir() {
        let tmp = tempdir().unwrap();
        let state = AppState::new();

        let info = open_project_for_test(&state, tmp.path()).unwrap();
        assert_eq!(info.path, tmp.path().to_str().unwrap());
        assert!(info.head.is_none(), "fresh project has no head");
        assert!(state.store_handle().is_some(), "store handle was set");
        assert_eq!(
            state.project_dir.lock().unwrap().as_deref(),
            Some(tmp.path())
        );
    }

    /// N1 (#421). A tool that runs off the store lock has written its
    /// output before the node that names it exists, so for that stretch the
    /// file is an orphan and the sweep an open runs would take it. Opening
    /// the project again, which the app lets the user do mid-turn, builds a
    /// fresh `Store`; the count of tools in flight has to be the project's,
    /// not that handle's.
    #[test]
    fn reopening_a_project_while_a_tool_runs_off_the_lock_does_not_sweep_its_output() {
        let tmp = tempdir().unwrap();
        let state = AppState::new();
        open_project_for_test(&state, tmp.path()).unwrap();
        let handle = state.store_handle().expect("store");
        handle
            .lock()
            .unwrap()
            .append(session::SessionNode {
                id: session::NodeId([0u8; 32]),
                parent: None,
                created_at: chrono::Utc::now(),
                label: None,
                reasoning: None,
                state: empty_session_state(),
                op: None,
            })
            .unwrap();

        // A tool is running without the lock, and has written its output.
        let running = handle.lock().unwrap().stage().unwrap();
        let derived = tools::derived_dir(tmp.path());
        std::fs::create_dir_all(&derived).unwrap();
        let output = derived.join("0123abcd-not-yet-named.wav");
        std::fs::write(&output, b"RIFF-not-yet-named").unwrap();

        open_project_for_test(&state, tmp.path()).unwrap();
        assert!(
            output.is_file(),
            "opening the project again swept the output of a tool that was running"
        );

        // The deferral is not a leak: once the tool is done the next open
        // removes what no node names.
        drop(running);
        open_project_for_test(&state, tmp.path()).unwrap();
        assert!(!output.exists(), "the orphan should go once nothing runs");
    }

    /// A node whose state differs by `length_samples`, so that appending two
    /// of them makes two nodes (ids hash the state, and the same state is the
    /// same node).
    fn an_edit(length_samples: u64) -> session::SessionNode {
        let mut state = empty_session_state();
        state.length_samples = length_samples;
        session::SessionNode {
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: None,
            reasoning: None,
            state,
            op: None,
        }
    }

    /// #501 item 1. The agent is built with the store that was open, and a
    /// turn keeps it until it ends. Opening the project that is already open
    /// during that turn used to build a second `Store` for the window, so the
    /// agent went on committing through one and the window read through the
    /// other: two writers on one folder, each with its own idea of the head.
    ///
    /// Re-opening the open project goes through the store it has. There is
    /// one writer, so what the agent commits is what the window sees.
    #[test]
    fn reopening_the_open_project_leaves_the_agent_and_the_window_one_store() {
        let tmp = tempdir().unwrap();
        let state = AppState::new();
        open_project_for_test(&state, tmp.path()).unwrap();
        // What the agent holds for the length of a turn.
        let agents = state.store_handle().expect("store");
        let first = agents.lock().unwrap().append(an_edit(1)).unwrap();

        let reopened = open_project_for_test(&state, tmp.path()).unwrap();

        let windows = state.store_handle().expect("store");
        assert!(
            Arc::ptr_eq(&agents, &windows),
            "re-opening the open project replaced its store: the agent mid-turn and the window \
             are now two writers on one folder"
        );
        // And the consequence, which is what the user would see: the agent
        // commits again, and the window's head is the agent's.
        let second = agents.lock().unwrap().append(an_edit(2)).unwrap();
        assert_eq!(
            windows.lock().unwrap().head(),
            Some(second),
            "the window's store did not see the agent's edit"
        );
        assert_eq!(
            reopened.head,
            Some(first.to_hex()),
            "the open reported the head it found, which was the first edit"
        );
    }

    /// The other half of the rule above: routing a re-open through the store
    /// it has must not make it a no-op. Opening a project reads it from disk,
    /// and a user who re-opens one that something else changed (the CLI, a
    /// copy dropped over it) expects to see that.
    #[test]
    fn reopening_the_open_project_still_reads_it_from_disk() {
        let tmp = tempdir().unwrap();
        let state = AppState::new();
        open_project_for_test(&state, tmp.path()).unwrap();

        // Another process moves the head: a store of its own on the folder.
        let mut elsewhere = Store::open(tmp.path()).unwrap();
        let moved = elsewhere.append(an_edit(7)).unwrap();
        assert_eq!(
            state.store_handle().unwrap().lock().unwrap().head(),
            None,
            "the open store cannot know yet"
        );

        let reopened = open_project_for_test(&state, tmp.path()).unwrap();

        assert_eq!(reopened.head, Some(moved.to_hex()));
        assert_eq!(
            state.store_handle().unwrap().lock().unwrap().head(),
            Some(moved),
            "the re-opened project did not pick up the head on disk"
        );
    }

    /// #501 item 2. The sweep decides what is unreferenced and then deletes
    /// it, and a tool that runs off the store lock stages (taking the lock),
    /// writes its output, and only later commits the node that names it. A
    /// sweep with no lock held could have its in-flight check pass just before
    /// such a tool stages, and then delete the output the tool wrote before
    /// the check could see it.
    ///
    /// So when the project being opened is the one already open, the sweep
    /// runs holding that store's lock: nothing can stage from it while the
    /// sweep checks and deletes. This stops the open at the point where the
    /// sweep would start and asks whether the lock is held there. (The
    /// closure stands in for the sweep, then runs the real one.)
    #[test]
    fn reopening_the_open_project_sweeps_while_holding_its_store_lock() {
        let tmp = tempdir().unwrap();
        let state = AppState::new();
        open_project_for_test(&state, tmp.path()).unwrap();
        let handle = state.store_handle().expect("store");

        let (at_the_sweep, opener_is_there) = std::sync::mpsc::channel();
        let (carry_on, opener_waits) = std::sync::mpsc::channel::<()>();
        let opener = {
            let state = state.clone();
            let dir = tmp.path().to_path_buf();
            std::thread::spawn(move || {
                open_project_with(&state, dir, |store, nodes| {
                    at_the_sweep.send(()).expect("the test is listening");
                    opener_waits.recv().expect("the test lets the sweep go on");
                    sweep_orphaned_audio_listed(store, nodes);
                })
            })
        };

        opener_is_there
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the open reached its sweep");
        // A tool that is about to stage takes the lock to do it.
        let could_stage = handle.try_lock().is_ok();
        carry_on.send(()).unwrap();
        opener.join().unwrap().unwrap();

        assert!(
            !could_stage,
            "the sweep ran without the open store's lock, so a tool could stage between its \
             in-flight check and its deletes and lose the output it had just written"
        );
    }

    /// #501, the case #514 left open. A turn is running on project A and the
    /// user opens B, then A again. `AppState` holds B by then, so A is not
    /// "the project already open", and the second open of A used to build a
    /// second `Store` for the folder while the turn still held the first:
    /// two writers on A.
    ///
    /// A store that is still alive for a folder (here: the one the turn
    /// holds) is the one any open of that folder gets, so the window and the
    /// turn are one writer again.
    #[test]
    fn a_project_opened_again_after_another_shares_the_store_a_turn_still_holds() {
        let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
        let state = AppState::new();
        open_project_for_test(&state, a.path()).unwrap();
        // What the agent holds for the length of a turn.
        let turns = state.store_handle().expect("store");
        let first = turns.lock().unwrap().append(an_edit(1)).unwrap();

        open_project_for_test(&state, b.path()).unwrap();
        assert!(
            !Arc::ptr_eq(&turns, &state.store_handle().expect("store")),
            "B must not be on A's store"
        );

        let reopened = open_project_for_test(&state, a.path()).unwrap();

        let windows = state.store_handle().expect("store");
        assert!(
            Arc::ptr_eq(&turns, &windows),
            "opening A again after B built a second store for A while the turn still held the \
             first: two writers on one folder"
        );
        assert_eq!(
            state.project_dir.lock().unwrap().as_deref(),
            Some(a.path()),
            "the open project is A again"
        );
        // And the consequence: what the turn commits is what the window sees.
        let second = turns.lock().unwrap().append(an_edit(2)).unwrap();
        assert_eq!(
            windows.lock().unwrap().head(),
            Some(second),
            "the window's store did not see the turn's edit"
        );
        assert_eq!(reopened.head, Some(first.to_hex()));
    }

    /// #501 item 2, for the same case. The sweep an open runs must hold the
    /// lock a tool takes to stage, and the store a turn holds is the one a
    /// tool stages from. Opening A again after B has to sweep under *that*
    /// store's lock, not under a second store's that nothing stages from.
    /// Same method as the test above for the project already open: stop the
    /// open where the sweep would start and try the turn's lock.
    #[test]
    fn a_project_opened_again_after_another_sweeps_under_the_lock_the_turn_stages_with() {
        let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
        let state = AppState::new();
        open_project_for_test(&state, a.path()).unwrap();
        let turns = state.store_handle().expect("store");
        open_project_for_test(&state, b.path()).unwrap();

        let (at_the_sweep, opener_is_there) = std::sync::mpsc::channel();
        let (carry_on, opener_waits) = std::sync::mpsc::channel::<()>();
        let opener = {
            let state = state.clone();
            let dir = a.path().to_path_buf();
            std::thread::spawn(move || {
                open_project_with(&state, dir, |store, nodes| {
                    at_the_sweep.send(()).expect("the test is listening");
                    opener_waits.recv().expect("the test lets the sweep go on");
                    sweep_orphaned_audio_listed(store, nodes);
                })
            })
        };

        opener_is_there
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the open reached its sweep");
        // A tool that is about to stage takes the turn's lock to do it.
        let could_stage = turns.try_lock().is_ok();
        carry_on.send(()).unwrap();
        opener.join().unwrap().unwrap();

        assert!(
            !could_stage,
            "the sweep ran without the lock of the store the turn stages from, so a tool could \
             stage between its in-flight check and its deletes and lose the output it had just \
             written"
        );
    }

    /// The output of a tool that is running off the lock survives A, then B,
    /// then A again, and goes once the tool is done. (The in-flight count is
    /// the project's, shared by every `Store` on it, so this holds without
    /// the registry; it guards the sweep against being skipped or run on
    /// anything else.)
    #[test]
    fn a_project_opened_again_after_another_keeps_the_output_of_a_tool_still_running() {
        let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
        let state = AppState::new();
        open_project_for_test(&state, a.path()).unwrap();
        let turns = state.store_handle().expect("store");
        turns.lock().unwrap().append(an_edit(1)).unwrap();

        let running = turns.lock().unwrap().stage().unwrap();
        let derived = tools::derived_dir(a.path());
        std::fs::create_dir_all(&derived).unwrap();
        let output = derived.join("0123abcd-not-yet-named.wav");
        std::fs::write(&output, b"RIFF-not-yet-named").unwrap();

        open_project_for_test(&state, b.path()).unwrap();
        open_project_for_test(&state, a.path()).unwrap();
        assert!(
            output.is_file(),
            "opening A again swept the output of a tool that was running"
        );

        drop(running);
        open_project_for_test(&state, b.path()).unwrap();
        open_project_for_test(&state, a.path()).unwrap();
        assert!(!output.exists(), "the orphan should go once nothing runs");
    }

    /// The registry is a view of what is alive, not an owner. Once the turn
    /// lets go of A's store and the window has moved to B, nothing holds it,
    /// and the next open of A builds a store from the folder as it is then.
    #[test]
    fn a_store_nobody_holds_any_more_is_not_kept_for_the_next_open() {
        let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
        let state = AppState::new();
        open_project_for_test(&state, a.path()).unwrap();
        let turns = state.store_handle().expect("store");
        let weak = Arc::downgrade(&turns);
        turns.lock().unwrap().append(an_edit(1)).unwrap();

        open_project_for_test(&state, b.path()).unwrap();
        assert!(
            weak.upgrade().is_some(),
            "the turn still holds A's store, so it is alive"
        );
        drop(turns);
        assert_eq!(
            weak.strong_count(),
            0,
            "A's store outlived its last holder: whatever remembers it must not own it"
        );

        // The folder moves on while nothing has it open.
        let mut elsewhere = Store::open(a.path()).unwrap();
        let moved = elsewhere.append(an_edit(9)).unwrap();

        let reopened = open_project_for_test(&state, a.path()).unwrap();
        assert_eq!(
            reopened.head,
            Some(moved.to_hex()),
            "the new store did not read the folder"
        );
        assert_eq!(
            state.store_handle().unwrap().lock().unwrap().head(),
            Some(moved)
        );
        assert_eq!(weak.strong_count(), 0, "the old store came back");
    }

    /// Two folders are two projects whatever their stores are doing: opening
    /// one never hands back the other's store.
    #[test]
    fn two_different_folders_never_share_a_store() {
        let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
        let state = AppState::new();
        open_project_for_test(&state, a.path()).unwrap();
        let of_a = state.store_handle().expect("store");
        open_project_for_test(&state, b.path()).unwrap();
        let of_b = state.store_handle().expect("store");
        assert!(!Arc::ptr_eq(&of_a, &of_b), "A and B share a store");

        // Back and forth, each open gets its own folder's store.
        open_project_for_test(&state, a.path()).unwrap();
        assert!(Arc::ptr_eq(&of_a, &state.store_handle().unwrap()));
        open_project_for_test(&state, b.path()).unwrap();
        assert!(Arc::ptr_eq(&of_b, &state.store_handle().unwrap()));
        assert_eq!(of_a.lock().unwrap().project_dir(), a.path());
        assert_eq!(of_b.lock().unwrap().project_dir(), b.path());
    }

    /// One folder under two spellings (a `..` in the path, a symlink) is one
    /// project, as for the in-flight count (`session::store`): the registry
    /// tells folders apart by identity (`session::live`, #566).
    #[test]
    fn two_spellings_of_one_folder_share_a_store() {
        let tmp = tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let state = AppState::new();
        open_project_for_test(&state, &a).unwrap();
        let of_a = state.store_handle().expect("store");

        open_project_for_test(&state, &b).unwrap();
        let dotdot = tmp.path().join("b").join("..").join("a");
        open_project_for_test(&state, &dotdot).unwrap();
        assert!(
            Arc::ptr_eq(&of_a, &state.store_handle().unwrap()),
            "`b/../a` is a second store for the folder `a`"
        );
        // The store keeps the spelling it was made with, which is what a
        // staged edit is checked against when it commits.
        assert_eq!(of_a.lock().unwrap().project_dir(), a);

        #[cfg(unix)]
        {
            let link = tmp.path().join("link-to-a");
            std::os::unix::fs::symlink(&a, &link).unwrap();
            open_project_for_test(&state, &b).unwrap();
            open_project_for_test(&state, &link).unwrap();
            assert!(
                Arc::ptr_eq(&of_a, &state.store_handle().unwrap()),
                "a symlink to the folder `a` is a second store for it"
            );
        }
    }

    // ---- A project folder replaced at the same path (#566) -------------

    /// Put another folder at `project`, as a restore from a backup or a
    /// trash-and-recreate does. The old one is moved aside.
    fn replace_project_folder(project: &std::path::Path) {
        let aside = project.with_extension("old");
        std::fs::rename(project, &aside).unwrap();
        std::fs::create_dir(project).unwrap();
    }

    fn refused_as_replaced(got: Result<ProjectInfo, CommandError>) {
        match got {
            Err(CommandError::Session(session::Error::FolderReplaced { .. })) => {}
            other => panic!("expected FolderReplaced, got {other:?}"),
        }
    }

    /// `/p` is open, a turn holds the store, and `/p` is replaced. A store
    /// for the new folder would start with nothing in flight beside the
    /// turn's, which writes by path into it; its open sweep could delete a
    /// file the turn's off-lock tool had just written. So the open is refused
    /// while anything but the window holds the old store, and the window keeps
    /// its project.
    #[test]
    fn a_replaced_project_folder_is_refused_while_a_turn_holds_the_old_store() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let state = AppState::new();
        open_project_for_test(&state, &project).unwrap();
        let turn = state.store_handle().expect("store");
        turn.lock().unwrap().append(an_edit(1)).unwrap();
        replace_project_folder(&project);

        refused_as_replaced(open_project_for_test(&state, &project));

        assert!(
            Arc::ptr_eq(&turn, &state.store_handle().unwrap()),
            "the window lost the project the turn is working in"
        );
        assert_eq!(
            state.project_dir.lock().unwrap().as_deref(),
            Some(project.as_path())
        );

        // The turn ends: only the window holds the old store, and the user
        // can open the restored project.
        drop(turn);
        let reopened = open_project_for_test(&state, &project).unwrap();
        assert_eq!(reopened.head, None, "the new folder is empty");
        let fresh = state.store_handle().unwrap();
        assert_eq!(fresh.lock().unwrap().project_dir(), project);
        assert_eq!(fresh.lock().unwrap().head(), None);
    }

    /// A turn holds the agent's lock for its whole length. With no clone of
    /// the store to count, the lock alone says a turn is running.
    #[test]
    fn a_replaced_project_folder_is_refused_while_the_agent_is_in_a_turn() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let state = AppState::new();
        open_project_for_test(&state, &project).unwrap();
        replace_project_folder(&project);

        let in_a_turn = state.agent.try_lock().unwrap();
        refused_as_replaced(open_project_for_test(&state, &project));
        drop(in_a_turn);

        open_project_for_test(&state, &project).expect("the turn is over");
    }

    /// An edit a tool runs off the store's lock holds no handle of the
    /// store's, only the folder's in-flight count.
    #[test]
    fn a_replaced_project_folder_is_refused_while_an_edit_is_staged() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let state = AppState::new();
        open_project_for_test(&state, &project).unwrap();
        let running = state
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .stage()
            .unwrap();
        replace_project_folder(&project);

        refused_as_replaced(open_project_for_test(&state, &project));
        drop(running);

        open_project_for_test(&state, &project).expect("the edit is over");
    }

    /// The usual case: nothing is running, and the window and the idle agent
    /// hold the old store. Both are let go, the path opens as the new folder,
    /// and the agent is rebuilt on it.
    #[test]
    fn a_replaced_project_folder_opens_once_only_the_window_and_the_idle_agent_hold_it() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let state = AppState::new();
        state
            .agent_settings
            .set_active_provider("ollama".to_string());
        open_project_for_test(&state, &project).unwrap();
        state
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .append(an_edit(1))
            .unwrap();
        let build_agent = |state: &AppState| {
            let mut slot = state.agent.try_lock().unwrap();
            crate::agent_settings::rebuild_agent_from(
                state,
                &mut slot,
                |_| None,
                |_| None,
                |_| None,
            );
            assert!(slot.is_some(), "precondition: an agent holds the store");
        };
        build_agent(&state);
        let old = Arc::downgrade(&state.store_handle().unwrap());
        replace_project_folder(&project);

        let reopened = open_project_for_test(&state, &project).unwrap();

        assert_eq!(reopened.head, None, "the new folder is empty");
        assert_eq!(old.strong_count(), 0, "the old store is still held");
        assert!(
            state.agent.try_lock().unwrap().is_none(),
            "the idle agent still holds the old store"
        );
        build_agent(&state);
        let agent_store = state
            .agent
            .try_lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .store()
            .clone();
        assert!(Arc::ptr_eq(&agent_store, &state.store_handle().unwrap()));
    }

    /// The window's mix is of the project that was open (#607). Letting the
    /// window's project go for a replaced folder lets its hold go too, with
    /// no `set_open_project` after it: the retry of the open could fail, and
    /// the hold would keep the old project's cache entry out of eviction.
    #[test]
    fn letting_go_of_a_replaced_project_releases_the_window_mix_as_well() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let state = AppState::new();
        open_project_for_test(&state, &project).unwrap();
        let cache = tools::PreviewCache::in_dir(&project, tools::preview_cache::CACHE_DIR);
        let hold = cache.hold(session::NodeId([7; 32]));
        let displaced = state.window_mix.lock().unwrap().replace(hold);
        assert!(displaced.is_none());
        assert!(state.window_mix.lock().unwrap().is_held(), "precondition");
        replace_project_folder(&project);
        // A fresh handle to the store would be a holder besides the window's.
        assert!(state.store_handle().is_some());

        assert!(release_replaced_project(&state, &project));

        assert!(
            state.store_handle().is_none(),
            "the window kept the old project"
        );
        assert!(
            !state.window_mix.lock().unwrap().is_held(),
            "the old project's mix is still held out of eviction"
        );
    }

    /// And nothing is released when nothing was let go.
    #[test]
    fn a_refused_release_leaves_the_window_mix_held() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let state = AppState::new();
        open_project_for_test(&state, &project).unwrap();
        let cache = tools::PreviewCache::in_dir(&project, tools::preview_cache::CACHE_DIR);
        let hold = cache.hold(session::NodeId([8; 32]));
        let displaced = state.window_mix.lock().unwrap().replace(hold);
        assert!(displaced.is_none());
        replace_project_folder(&project);
        let turn = state.store_handle().unwrap();

        assert!(!release_replaced_project(&state, &project));

        assert!(state.window_mix.lock().unwrap().is_held());
        assert!(Arc::ptr_eq(&turn, &state.store_handle().unwrap()));
    }

    /// A live store keeps the spelling of the folder it was made with, and
    /// a spelling can stop reaching the folder while the store lives: open A
    /// through a symlink, let a turn hold the store, open B, remove the
    /// symlink, open A by its real path. Reading the folder again through the
    /// store's own spelling would create an empty folder where the symlink was
    /// and hand the window and the turn a project with no history.
    ///
    /// The folder is read through the spelling the user gave instead, into the
    /// same store, so the turn and the window stay one writer on the real
    /// folder. An edit staged before that carries the old spelling, and its
    /// commit is refused ("another project") rather than landing in a folder
    /// that is not the project.
    #[cfg(unix)]
    #[test]
    fn a_live_store_whose_spelling_no_longer_resolves_is_read_through_the_one_given() {
        let tmp = tempdir().unwrap();
        let (real, other, link) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("l"),
        );
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let state = AppState::new();

        open_project_for_test(&state, &link).unwrap();
        let turns = state.store_handle().expect("store");
        let first = turns.lock().unwrap().append(an_edit(1)).unwrap();
        // A tool the turn has running, staged under the symlink's spelling.
        let running = turns.lock().unwrap().stage().unwrap();

        open_project_for_test(&state, &other).unwrap();
        std::fs::remove_file(&link).unwrap();
        let reopened = open_project_for_test(&state, &real).unwrap();

        assert!(
            !link.exists(),
            "the folder was read through a spelling that no longer reaches it, which made a new \
             folder there"
        );
        let windows = state.store_handle().expect("store");
        assert!(
            Arc::ptr_eq(&turns, &windows),
            "the turn and the window are two writers"
        );
        assert_eq!(
            reopened.head,
            Some(first.to_hex()),
            "the project opened with no history"
        );
        assert_eq!(windows.lock().unwrap().head(), Some(first));
        assert_eq!(windows.lock().unwrap().project_dir(), real);
        assert_eq!(
            state.project_dir.lock().unwrap().as_deref(),
            Some(real.as_path())
        );
        assert!(
            matches!(
                turns.lock().unwrap().commit(running),
                Err(session::Error::Staged(_))
            ),
            "an edit staged under the old spelling must be refused, not written to it"
        );

        // From here the turn writes to the real folder.
        let second = turns.lock().unwrap().append(an_edit(2)).unwrap();
        assert_eq!(Store::open(&real).unwrap().head(), Some(second));
        assert!(!link.exists());
    }

    #[test]
    fn open_project_rejects_relative_path() {
        let state = AppState::new();
        let err = open_project_for_test(&state, std::path::Path::new("relative/path"))
            .expect_err("should reject relative path");
        assert!(matches!(err, CommandError::InvalidPath(_)), "got {err:?}");
    }

    /// Letting the window's project go for a replaced folder drops the agent
    /// too, and an agent on the plan hands its rung back first.
    #[test]
    fn letting_go_of_a_replaced_project_lets_go_of_the_plans_provider() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let config = tempdir().unwrap();
        let (handle, _store) = crate::chatgpt::test_support::signed_in_handle(config.path());
        let mut state = AppState::new();
        state.chatgpt = handle;
        state
            .agent_settings
            .set_active_provider("chatgpt".to_string());
        open_project_for_test(&state, &project).unwrap();
        {
            let mut slot = state.agent.try_lock().unwrap();
            crate::agent_settings::rebuild_agent_from(
                &state,
                &mut slot,
                |_| None,
                |_| None,
                |_| None,
            );
            assert!(slot.is_some(), "precondition");
        }
        assert!(state.chatgpt.has_agent(), "precondition");
        state
            .chatgpt
            .agent_provider()
            .unwrap()
            .adopt_rung(ai::chatgpt::provider::ToolRung::Flat);
        replace_project_folder(&project);

        assert!(release_replaced_project(&state, &project));

        assert!(state.agent.try_lock().unwrap().is_none());
        assert!(
            !state.chatgpt.has_agent(),
            "the provider is still the agent's"
        );
        assert_eq!(
            state.chatgpt.new_agent_provider().tool_rung(),
            ai::chatgpt::provider::ToolRung::Flat,
            "and the rung it found was kept"
        );
    }
}
