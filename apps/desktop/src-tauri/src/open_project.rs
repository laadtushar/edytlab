//! The project the window has open: opening it, switching to another, and
//! letting go of one whose folder was replaced (ADR 0006, stages 1 and 2 of 4).
//!
//! The open path is one sequence. [`open_project_with`] is what the
//! `open_project` command and the Save As reopen run, and
//! [`open_default_project`] is what `lib.rs` runs for the default project at
//! startup, so the two cannot drift.
//!
//! # Lock order
//!
//! The registry's lock (`session::live::Registry`) is a leaf: nothing is taken
//! while it is held, no store is dropped under it, and it may itself be taken
//! while a store or engine lock is held (`batch_apply` and `tools::rederive`
//! open folders of their own from inside a tool that holds the project's
//! store). It cannot deadlock because the registry never waits for anything
//! under its lock.
//!
//! **Opening** ([`open_project_with`]): the store's lock is taken alone, before
//! the sweep, and kept until the store is in place; nothing in between takes
//! the registry, the engine or the dispatcher. [`set_open_project`] then writes
//! the `store` and `project_dir` slots together (the `store` slot's lock, then
//! `project_dir`'s), after the store's is released, and last releases the
//! window's mix, alone.
//!
//! **Replacing a folder** ([`release_replaced_project`]) holds a store's lock
//! across the window's slots, taking locks in this order: the agent's
//! (`try_lock_owned`, never waited for) -> the registry
//! (`Store::replaced_holder`, a leaf, alone) -> the old store's (`try_lock`,
//! never waited for, held until the window has let go) -> the `store` slot ->
//! `project_dir`; and then, with all of those let go, the window-mix lock
//! (`AppState::release_window_mix`, taken alone, as in [`set_open_project`]).
//!
//! Nothing reverses these orders: the agent's lock comes before the slot
//! everywhere, nothing takes a store's lock while holding the slot
//! (`store_handle()` drops it before its caller locks the store), and
//! `run_track_tool_at_project` (and the punch apply path) take the captured
//! store then the `store` slot for the identity check, releasing the slot
//! before engine and dispatcher.
//!
//! **Reads** (stage 2): [`head_hex`], [`node`], [`head_node_if_open`],
//! [`head_nodes`], [`head_annotations`], [`head_node_and_dir`] and [`trail`]
//! are what the read commands ask for, so none of them takes the `store` or
//! `project_dir` slot itself. Each locks the store alone, copies out what it
//! returns and lets the lock go before it answers: no read holds the store
//! across the engine, the dispatcher or any file work that is not the read
//! itself. They wait for the store's lock, which a running tool can hold for
//! its whole length, so a command calls them on the blocking pool.
//!
//! **The type gate** (#566): [`set_open_project`] takes a [`LiveStore`], whose
//! field is private to `session::live`, so only a store the registry made can
//! become the open project (the `compile_fail` doctest on `LiveStore`, in
//! `session::live`, keeps that true).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use session::{LiveStore, SessionNode, Store};

use crate::commands::{edytlab_home, lock_std, sweep_orphaned_audio, CommandError, ProjectInfo};
use crate::state::AppState;

/// Make `store` the open project's store and `dir` its directory.
///
/// `store` is the project's live store, as `session::Store::open_shared`
/// gave it out. Nothing else is accepted: a [`LiveStore`] is made only by the
/// registry, so an open of the folder later finds this store while anything
/// holds it instead of building another (#566).
///
/// The two are written together, holding the `store` slot's lock for both, so
/// a reader that sees the new store sees the new directory too. The order is
/// the `store` slot, then the `project_dir` slot; no code takes them the other
/// way round. The window's mix is released last, with no lock held.
pub fn set_open_project(state: &AppState, store: LiveStore, dir: PathBuf) {
    // A crash report never names the folder (#958).
    state.crash_reports.redact_path(&dir, "<project>");
    {
        let mut slot = state.store.lock().expect("store mutex poisoned");
        *slot = Some(store);
        *state
            .project_dir
            .lock()
            .expect("project_dir mutex poisoned") = Some(dir);
    }
    state.release_window_mix();
}

/// Open the default project at startup: shared, swept under the store's lock
/// as an open of a project is (#501), `allow_assets` told the folder, and made
/// the open project. Shared, so a project opened again later finds this store
/// while anything still holds it.
pub(crate) fn open_default_project(
    state: &AppState,
    dir: &Path,
    allow_assets: impl FnOnce(&Path),
) -> Result<(), session::Error> {
    let store = Store::open_shared(dir)?;
    if let Ok(held) = store.lock() {
        sweep_orphaned_audio(&held);
    }
    allow_assets(dir);
    set_open_project(state, store, dir.to_path_buf());
    Ok(())
}

/// [`open_project_inner`] with the sweep of unreferenced derived audio
/// handed in, so a test can stop at the moment it would run.
///
/// **A project that already has a live store** goes through that store
/// (#501). The agent holds the store it was built with for the length of a
/// turn, so a second `Store` for the same folder would leave the agent and
/// the window as two writers, each with its own idea of the head. That is
/// so when the project being opened is the one open, and as much when the
/// user opened another project and came back during the turn: `AppState`
/// holds the other then, but the turn's store is still alive and the
/// registry (`session::live`, reached through `Store::open_shared_status`)
/// hands it out, whichever spelling of the folder the open was given
/// (#566). The folder is read again, as an open does, into the same
/// `Arc<Mutex<Store>>` (`Store::reread_into`, in place, under the lock), and
/// `AppState` is pointed at it; the agent and every command keep one handle
/// and one lock. A folder that a private writer has open (a `batch_apply` in
/// progress, say) is refused: `Error::AlreadyOpen`.
///
/// **A folder replaced at the same path** (restored from a backup over
/// itself, or trashed and made again) has a new identity, and the store of the
/// old one still writes by path into it, so a store for the new one beside it
/// would be a second writer with nothing in flight
/// (`session::live`, `Error::FolderReplaced`). When the only holders of the
/// old store are the window's and the idle agent's (no turn, no staged edit,
/// no command using it) they are let go and the path opens fresh
/// ([`release_replaced_project`]); otherwise the open is refused, and says
/// to wait for the assistant's turn to end and open the project again.
///
/// The sweep then runs holding that lock. A tool that runs off the lock
/// takes it to stage, so with it held no tool can stage between the sweep's
/// in-flight check and its deletes, which would lose the output it had
/// written and no node names yet. A project with no live store is swept the
/// same way, under the lock of the store just registered for it, which
/// nothing can have staged from yet.
///
/// **A copy that has lost audio its original still has** (a copy saved by
/// 0.6.0, whose open swept its `derived/`, #612) is put right after the
/// sweep: what to copy in is planned with the lock held, from the nodes
/// the open listed once for the sweep and for this, at no file system cost
/// for a project that is not a copy (`tools::repair::plan_repair_listed`);
/// a staged handle is taken from the live
/// store, and the files are copied on a thread of their own once the lock
/// is let go ([`repair_in_background`]). The open does not wait for the
/// copy, and a copy that fails is logged and skipped. While the handle
/// lives, the orphan sweep, the reclaimer and compaction wait (rule 0 in
/// `tools::reclaim`), as they do for Save As's copy.
///
/// Lock order: see the module's doc comment.
pub(crate) fn open_project_with(
    state: &AppState,
    path: PathBuf,
    sweep: impl FnOnce(&Store, &[SessionNode]),
) -> Result<ProjectInfo, CommandError> {
    if !path.is_absolute() {
        return Err(CommandError::InvalidPath(format!(
            "expected absolute path, got `{}`",
            path.display()
        )));
    }
    let path_str = path
        .to_str()
        .ok_or_else(|| CommandError::InvalidPath("project path is not valid UTF-8".into()))?
        .to_string();
    let opened = match Store::open_shared_status(&path) {
        Err(session::Error::FolderReplaced { path: replaced }) => {
            // The path names another folder than the one a store is open on.
            // The window's own store of the old folder is let go if nothing
            // else holds it; a turn's, or a staged edit's, is not, and the
            // user is told to wait for it.
            if !release_replaced_project(state, &path) {
                return Err(session::Error::FolderReplaced { path: replaced }.into());
            }
            Store::open_shared_status(&path)?
        }
        other => other?,
    };
    let is_new = opened.is_new();
    let live = opened.into_store();
    let mut held = lock_std(&live, "store")?;
    // A store built just now has read the folder. A live one is read again,
    // in place (`Store::reread_into`), under its own spelling of the folder
    // where that still reaches it: a staged edit refuses to commit into a
    // store whose `project_dir` differs from the one it was staged from. A
    // spelling that has stopped reaching the folder (a symlink removed since,
    // or pointed elsewhere) is not read through: that would make an empty
    // folder there and hand the project an empty history. The spelling given
    // is read instead, into the same store, so the turn and the window stay
    // one writer on the real folder, and an edit staged under the old
    // spelling is refused at its commit.
    if !is_new {
        held.reread_into(&path)?;
    }
    let store: &Store = &held;
    // Listed once, for the sweep and for the repair of a copy. A store whose
    // nodes cannot be read names nothing, so it is neither swept nor
    // repaired.
    let listed = store.list_nodes();
    if let Ok(nodes) = &listed {
        sweep(store, nodes);
    }
    let head_hex = store.head().map(|id| id.to_hex());
    let repair = listed
        .as_deref()
        .ok()
        .and_then(|nodes| plan_repair(store, nodes, store));

    // A project is now a thing with a name and a history of being
    // opened (#156), not just a folder that happens to contain a store.
    // Neither write is allowed to stop the project opening: a read-only
    // folder still has readable audio in it.
    let now = chrono::Utc::now().to_rfc3339();
    let meta = crate::project::touch_opened(&path, &now);
    let _ = crate::project::push_recent(
        &edytlab_home(),
        crate::project::RecentProject {
            path: path_str.clone(),
            name: meta.name,
            last_opened_at: Some(now),
        },
    );

    let dir = held.project_dir().to_path_buf();
    drop(held);
    set_open_project(state, live, dir);
    if let Some((plan, staged)) = repair {
        repair_in_background(plan, staged);
    }

    Ok(ProjectInfo {
        path: path_str,
        head: head_hex,
    })
}

/// The folder at `path` was replaced and the store of the old one is still
/// alive (`Error::FolderReplaced`): let go of the window's project and the
/// idle agent's handle on it, so the path can be opened as the new folder it
/// is. `true` when they were let go, which is when nothing else holds that
/// store; `false` and nothing changed otherwise (#566).
///
/// - A turn holds the agent's lock for its whole length, so a lock that cannot
///   be taken is a turn running (or a rebuild about to run): not let go.
/// - A staged edit that runs off the store's lock holds no handle of the
///   store's, only the folder's in-flight count, so the count is looked at
///   too, **with the old store's lock held until the window has let go**: a
///   command cannot lock the store and stage an edit between the check and
///   the release. (Had the check been done without it, the alternative was to
///   put the old store back in the slot when the retry fails.)
/// - The store must be the window's own, and nobody else may hold it. The
///   count of its handles is taken with the window's slot locked
///   ([`AppState::release_open_project_if_exclusive`]): the slot's, this
///   function's and the agent's, if the agent was built on it.
///
/// **Lock order**: see the module's doc comment.
pub(crate) fn release_replaced_project(state: &AppState, path: &Path) -> bool {
    let Ok(mut agent) = Arc::clone(&state.agent).try_lock_owned() else {
        return false;
    };
    let Some(stale) = Store::replaced_holder(path) else {
        return false;
    };
    let idle = match stale.try_lock() {
        Ok(held) if held.staged_in_flight() == 0 => held,
        _ => return false,
    };
    let agent_holds = agent
        .as_ref()
        .is_some_and(|agent| Arc::ptr_eq(agent.store(), stale.as_arc()));
    let released = state.release_open_project_if_exclusive(&stale, usize::from(agent_holds));
    drop(idle);
    if !released {
        return false;
    }
    *agent = None;
    // Not the plan's agent any more: its rung is kept for the next one.
    state.chatgpt.agent_replaced_by_another_provider();
    drop(agent);
    // The window's mix was of the project just let go, and its hold is
    // released with no other lock held, as that lock is taken alone (#607).
    state.release_window_mix();
    true
}

/// What to copy into the project `store` reads from the project it was
/// copied from (`tools::repair`), and a staged handle on `live`, the
/// project's live store, to keep the deleters away while it is copied.
/// `None` when there is nothing to copy, or no handle could be taken (then
/// the copy waits for the next open). Called with the store's lock held.
fn plan_repair(
    store: &Store,
    nodes: &[SessionNode],
    live: &Store,
) -> Option<(tools::repair::RepairPlan, Store)> {
    let plan =
        tools::repair::plan_repair_listed(store, nodes, tools::reclaim::DEFAULT_DERIVED_CAP_BYTES);
    if plan.is_empty() {
        return None;
    }
    match live.stage() {
        Ok(staged) => Some((plan, staged)),
        Err(e) => {
            tracing::warn!(error = %e, "could not hold the project to copy its audio in");
            None
        }
    }
}

/// Copy in what `plan` lists on a thread of its own, holding `staged` (a
/// handle that writes nothing, and counts as in flight) until it is done.
/// Takes no lock. If no thread can be started the handle goes with the
/// closure and nothing is copied until the next open.
fn repair_in_background(plan: tools::repair::RepairPlan, staged: Store) {
    let spawned = std::thread::Builder::new()
        .name("copy-audio-home".into())
        .spawn(move || {
            let report = tools::repair::apply_repair(&plan);
            drop(staged);
            tracing::info!(
                copied = report.copied,
                bytes = report.bytes,
                already_there = report.already_there,
                failed = report.failed,
                left_for_space = report.left_for_space,
                "copied in the audio this project names from the project it was copied from"
            );
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "could not start copying the project's audio in");
    }
}

// ---------------------------------------------------------------------------
// Reads (stage 2). Each takes the store's lock alone, copies out, lets go.
// ---------------------------------------------------------------------------

/// The open project's store, or [`CommandError::NoSession`].
fn open_store(state: &AppState) -> Result<Arc<std::sync::Mutex<Store>>, CommandError> {
    state.store_handle().ok_or(CommandError::NoSession)
}

/// The open project's folder, or [`CommandError::NoSession`].
pub(crate) fn project_dir(state: &AppState) -> Result<PathBuf, CommandError> {
    let dir = lock_std(&state.project_dir, "project_dir")?;
    dir.clone().ok_or(CommandError::NoSession)
}

/// The head, as hex. `NoSession` with no project open or no head.
pub(crate) fn head_hex(state: &AppState) -> Result<String, CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    Ok(head.to_hex())
}

/// The node named by the hex `id`.
pub(crate) fn node(state: &AppState, id: &str) -> Result<SessionNode, CommandError> {
    let handle = open_store(state)?;
    let node_id =
        session::NodeId::from_hex(id).map_err(|_| CommandError::InvalidNodeId(id.to_owned()))?;
    let store = lock_std(&handle, "store")?;
    Ok(store.get(node_id)?)
}

/// The node at the head and the store's folder, read under one lock (a
/// caller that writes into the folder does so after the lock is let go).
pub(crate) fn head_node_and_dir(state: &AppState) -> Result<(SessionNode, PathBuf), CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    let node = store.get(head)?;
    Ok((node, store.project_dir().to_path_buf()))
}

/// The node at the head, or `None` when no project is open or it has no head:
/// for a reader whose answer to both is an empty one.
pub(crate) fn head_node_if_open(state: &AppState) -> Result<Option<SessionNode>, CommandError> {
    let Some(handle) = state.store_handle() else {
        return Ok(None);
    };
    let store = lock_std(&handle, "store")?;
    let Some(head) = store.head() else {
        return Ok(None);
    };
    Ok(Some(store.get(head)?))
}

/// Every node, and the head as hex (`None` when there is none).
pub(crate) fn head_nodes(
    state: &AppState,
) -> Result<(Vec<SessionNode>, Option<String>), CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let nodes = store.list_nodes()?;
    let head = store.head().map(|id| id.to_hex());
    Ok((nodes, head))
}

/// The annotations (markers and region labels) visible at the head.
pub(crate) fn head_annotations(state: &AppState) -> Result<Vec<session::Annotation>, CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    Ok(store.annotations_for(head)?)
}

/// The path the user has taken through the project's nodes. Reads files, and
/// takes no store lock: only the folder's slot, for an instant.
pub(crate) fn trail(state: &AppState) -> Result<session::trail::HeadTrail, CommandError> {
    let dir = project_dir(state)?;
    Ok(session::trail::read_trail(&dir))
}

#[cfg(test)]
mod tests {
    //! The open path without Tauri `State`: an `AppState` and a folder.

    use super::*;
    use tempfile::tempdir;

    fn open(state: &AppState, dir: &Path) -> Result<ProjectInfo, CommandError> {
        open_project_with(state, dir.to_path_buf(), |_, _| {})
    }

    /// The folder at `project` is gone and another is made at its path.
    fn replace_folder(project: &Path) {
        std::fs::rename(project, project.with_extension("old")).unwrap();
        std::fs::create_dir(project).unwrap();
    }

    fn open_dir(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_open_puts_the_store_and_folder_in_the_window_and_reopening_keeps_one_store() {
        let tmp = tempdir().unwrap();
        let a = open_dir(tmp.path(), "a");
        let state = AppState::new();
        assert!(state.store_handle().is_none());

        let first = open(&state, &a).unwrap();
        let handle = state.store_handle().expect("the project is open");
        assert!(state.project_dir.lock().unwrap().is_some());

        // Opened again (replace and reread): the same store, read in place.
        let second = open(&state, &a).unwrap();
        assert_eq!(first.head, second.head);
        assert!(Arc::ptr_eq(&handle, &state.store_handle().unwrap()));
    }

    /// The default project goes through the same path: a shared store in the
    /// window's slot, its folder recorded, and the asset scope widened to it.
    #[test]
    fn the_default_project_opens_shared_into_the_window_and_allows_its_assets() {
        let tmp = tempdir().unwrap();
        let home = open_dir(tmp.path(), "default");
        let state = AppState::new();
        let mut allowed = None;

        open_default_project(&state, &home, |dir| allowed = Some(dir.to_path_buf())).unwrap();

        assert_eq!(allowed.as_deref(), Some(home.as_path()));
        assert_eq!(
            state.project_dir.lock().unwrap().as_deref(),
            Some(home.as_path())
        );
        let handle = state.store_handle().expect("the default project is open");
        // Opening the same folder later finds the store the default open made.
        open(&state, &home).unwrap();
        assert!(Arc::ptr_eq(&handle, &state.store_handle().unwrap()));
    }

    /// A folder that cannot be opened as a project is an error, and the
    /// window is left without a project rather than half-opened.
    #[test]
    fn a_default_project_that_cannot_open_leaves_the_window_empty() {
        let tmp = tempdir().unwrap();
        let not_a_folder = tmp.path().join("a-file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let state = AppState::new();
        let mut allowed = false;

        assert!(open_default_project(&state, &not_a_folder, |_| allowed = true).is_err());
        assert!(
            !allowed,
            "the asset scope was widened for a folder that did not open"
        );
        assert!(state.store_handle().is_none());
        assert!(state.project_dir.lock().unwrap().is_none());
    }

    /// A, B, A while a turn holds A's store: the window gets the turn's store
    /// back, not a second writer (#501, #566).
    #[test]
    fn opening_a_then_b_then_a_while_something_holds_a_shares_one_store() {
        let tmp = tempdir().unwrap();
        let a = open_dir(tmp.path(), "a");
        let b = open_dir(tmp.path(), "b");
        let state = AppState::new();
        open(&state, &a).unwrap();
        let turn = state.store_handle().unwrap();

        open(&state, &b).unwrap();
        assert!(!Arc::ptr_eq(&turn, &state.store_handle().unwrap()));

        open(&state, &a).unwrap();
        assert!(
            Arc::ptr_eq(&turn, &state.store_handle().unwrap()),
            "the window built a second store for a folder the turn holds"
        );
    }

    /// A replaced folder is refused while another holds the old store, with
    /// the message that tells the user to wait, and opens fresh once nothing
    /// does. The old store stays the window's when refused.
    #[test]
    fn a_replaced_folder_is_refused_while_held_and_opens_when_it_is_not() {
        let tmp = tempdir().unwrap();
        let project = open_dir(tmp.path(), "p");
        let state = AppState::new();
        open(&state, &project).unwrap();
        replace_folder(&project);

        let turn = state.store_handle().unwrap();
        let refused = open(&state, &project).unwrap_err();
        match &refused {
            CommandError::Session(session::Error::FolderReplaced { .. }) => {}
            other => panic!("expected FolderReplaced, got {other:?}"),
        }
        assert!(
            refused
                .to_string()
                .contains("wait for the assistant's turn"),
            "{refused}"
        );
        assert!(Arc::ptr_eq(&turn, &state.store_handle().unwrap()));

        drop(turn);
        open(&state, &project).unwrap();
        assert!(state.store_handle().is_some());
    }

    /// A running turn (the agent's lock held) is never waited for: nothing is
    /// let go, and the window keeps its project.
    #[test]
    fn a_held_agent_lock_stops_the_release_and_changes_nothing() {
        let tmp = tempdir().unwrap();
        let project = open_dir(tmp.path(), "p");
        let state = AppState::new();
        open(&state, &project).unwrap();
        replace_folder(&project);
        let before = state.store_handle().unwrap();

        let turn = state.agent.try_lock().unwrap();
        assert!(!release_replaced_project(&state, &project));
        drop(turn);

        assert!(Arc::ptr_eq(&before, &state.store_handle().unwrap()));
    }

    /// Append a node to the open project's store (it becomes the head) and
    /// answer its id as hex.
    fn append_node(state: &AppState) -> String {
        let handle = state.store_handle().expect("a project is open");
        let id = handle
            .lock()
            .unwrap()
            .append(SessionNode {
                id: session::NodeId([0u8; 32]),
                parent: None,
                created_at: chrono::Utc::now(),
                label: Some("test".into()),
                reasoning: None,
                state: session::SessionState {
                    tracks: Vec::new(),
                    bus_routing: session::BusGraph::default(),
                    master_chain: Vec::new(),
                    tempo_map: session::TempoMap::default(),
                    key_map: None,
                    transcript: None,
                    sample_rate: 48_000,
                    length_samples: 0,
                    annotations: Vec::new(),
                    sync_lock: false,
                },
                op: None,
            })
            .unwrap();
        id.to_hex()
    }

    /// Every read, on a project opened without Tauri `State`.
    #[test]
    fn the_reads_answer_from_the_open_project() {
        let tmp = tempdir().unwrap();
        let dir = open_dir(tmp.path(), "p");
        let state = AppState::new();

        // Nothing open: the reads that need a project say so, and the
        // transcript's reader answers with nothing.
        assert!(matches!(head_hex(&state), Err(CommandError::NoSession)));
        assert!(matches!(
            head_node_and_dir(&state),
            Err(CommandError::NoSession)
        ));
        assert!(matches!(head_nodes(&state), Err(CommandError::NoSession)));
        assert!(matches!(
            head_annotations(&state),
            Err(CommandError::NoSession)
        ));
        assert!(matches!(trail(&state), Err(CommandError::NoSession)));
        assert!(head_node_if_open(&state).unwrap().is_none());

        let info = open(&state, &dir).unwrap();
        // A project that has no node yet has no head: the same answers.
        assert!(info.head.is_none());
        assert!(matches!(head_hex(&state), Err(CommandError::NoSession)));
        assert!(head_node_if_open(&state).unwrap().is_none());
        let head = append_node(&state);

        assert_eq!(head_hex(&state).unwrap(), head);
        assert_eq!(node(&state, &head).unwrap().id.to_hex(), head);
        assert!(matches!(
            node(&state, "not hex"),
            Err(CommandError::InvalidNodeId(_))
        ));
        let (at_head, folder) = head_node_and_dir(&state).unwrap();
        assert_eq!(at_head.id.to_hex(), head);
        assert_eq!(folder, state.project_dir.lock().unwrap().clone().unwrap());
        assert_eq!(
            head_node_if_open(&state).unwrap().unwrap().id.to_hex(),
            head
        );
        let (nodes, graph_head) = head_nodes(&state).unwrap();
        assert_eq!(graph_head.as_deref(), Some(head.as_str()));
        assert!(nodes.iter().any(|n| n.id.to_hex() == head));
        assert!(head_annotations(&state).unwrap().is_empty());
        assert!(trail(&state).unwrap().trail.is_empty());
    }

    /// A read waits for the store's lock and takes nothing else: with a tool
    /// holding the store it answers once the tool lets go, and the engine's
    /// and the dispatcher's locks are free to take meanwhile.
    #[test]
    fn a_read_waits_only_on_the_store_lock() {
        let tmp = tempdir().unwrap();
        let dir = open_dir(tmp.path(), "p");
        let state = Arc::new(AppState::new());
        open(&state, &dir).unwrap();
        append_node(&state);
        let handle = state.store_handle().unwrap();
        let held = handle.lock().unwrap();

        let reader = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || head_hex(&state))
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!reader.is_finished(), "the read did not wait for the store");
        assert!(state.engine.try_lock().is_ok());
        assert!(state.dispatcher.try_lock().is_ok());
        drop(held);
        assert!(reader.join().unwrap().is_ok());
    }

    #[test]
    fn a_relative_path_is_refused() {
        let state = AppState::new();
        assert!(matches!(
            open(&state, Path::new("relative/dir")),
            Err(CommandError::InvalidPath(_))
        ));
    }
}
