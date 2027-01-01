//! The project the window has open: opening it, switching to another, and
//! letting go of one whose folder was replaced, reading its head's state, and
//! changing it: edits, head moves and Save As, and rendering it: the window's
//! mix, the A/B compare and an export (ADR 0006, all four stages).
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
//! while a store lock is held (`batch_apply` and `tools::rederive`
//! open folders of their own from inside a tool that holds the project's
//! store). It cannot deadlock because the registry never waits for anything
//! under its lock.
//!
//! **Opening** ([`open_project_with`]): the store's lock is taken alone, before
//! the sweep, and kept until the store is in place; nothing in between takes
//! the registry or the dispatcher. [`set_open_project`] then writes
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
//! (`Workspace::release_window_mix`, taken alone, as in [`set_open_project`]).
//!
//! Nothing reverses these orders: the agent's lock comes before the slot
//! everywhere, nothing takes a store's lock while holding the slot
//! (`store_handle()` drops it before its caller locks the store), and
//! `run_track_tool_at_project` (and the punch apply path) take the captured
//! store then the `store` slot for the identity check, releasing the slot
//! before the dispatcher.
//!
//! **Reads** (stage 2): [`head_hex`], [`node`], [`head_node_if_open`],
//! [`head_nodes`], [`head_annotations`], [`head_node_and_dir`] and [`trail`]
//! are what the read commands ask for, so none of them takes the `store` or
//! `project_dir` slot itself. Each locks the store alone, copies out what it
//! returns and lets the lock go before it answers: no read holds the store
//! across the dispatcher or any file work that is not the read
//! itself. They wait for the store's lock, which a running tool can hold for
//! its whole length, so a command calls them on the blocking pool.
//!
//! **Edits and head moves** (stage 3): [`run_track_tool`] (and
//! [`run_track_tool_at`], [`run_track_tool_at_project`] for a caller that names
//! the head or store it prepared against), [`load_files`], [`add_marker`],
//! [`remove_marker`], [`update_marker`], [`rename_node`], [`append_template`],
//! [`set_head_to`] (undo, redo, Set as head) and [`accept_head`] (Accept B).
//! Each takes the store's lock, does its write under it and lets go; a tool
//! takes **the store, then the dispatcher**, both held together for
//! one call and let go together (a tool needs both, and the head is read while
//! the store is still held so no caller can append in between). The dispatcher
//! is never waited for while the window's `store` or `project_dir` slot is
//! held, and the store's lock is never taken while a slot is held.
//! [`load_files`] takes both afresh for each file. A tool that renders takes a
//! render permit for the renderer call only (ADR 0011). Where an edit is made only if the head is still `expected`, the
//! check is made under the same hold of the store's lock the tool then runs
//! in. [`save_as`] holds the store for the length of the history copy only,
//! lets go, and then opens the copy through [`open_project_with`], whose order
//! is above. Undo and redo are the window's (`headTrail.ts`) and reach the
//! store only as [`set_head_to`]; a compaction is an agent tool
//! (`compact_session`), run by the turn through the dispatcher, and the window
//! forgets what it removed (`forgetRemoved`) when the turn ends, so neither has
//! a path of its own here. Every one of these can wait for the store's lock,
//! which a running tool can hold for its whole length, so a command calls them
//! on the blocking pool.
//!
//! **Renders** (stage 4): [`render_preview`], [`prepare_compare`],
//! [`end_compare`] and [`render_range`]. A render is `tools::render::node`
//! (ADR 0003), which takes **the store's lock, lets it go, then takes a render
//! permit** (`tools::render::RenderPermit`, one render at a time, ADR 0011)
//! for the renderer call only (it never holds the store across a mix), so a
//! render holds neither across the other and no dispatcher. The window's mix
//! (`Workspace::window_mix`) and the compare's holds (`Workspace::compare`) are
//! leaves: each is taken **alone**, after the renders have let the store and
//! their permit go (`render_preview` replaces the mix's hold, `prepare_compare`
//! begins the compare before its renders and opens it after them), and a hold
//! that is replaced or ended is dropped after its lock is let go, because
//! dropping one evicts files. Nothing takes the store, a slot or the
//! dispatcher while holding either. The window mix is also let go, alone,
//! by [`set_open_project`] and `release_replaced_project`. Every render waits
//! for the store's lock, which a running tool can hold for its whole length,
//! and for the render permit, and [`end_compare`] evicts files, so a command calls them on
//! the blocking pool.
//!
//! **The type gate** (#566): [`set_open_project`] takes a [`LiveStore`], whose
//! field is private to `session::live`, so only a store the registry made can
//! become the open project (the `compile_fail` doctest on `LiveStore`, in
//! `session::live`, keeps that true).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use session::{LiveStore, NodeHeader, NodeId, SessionNode, Store};

use crate::error::{lock_std, CmdResult, CommandError};
use crate::state::Workspace;
use crate::support::{
    render_warnings, sweep_orphaned_audio, sweep_orphaned_audio_listed, BatchLoadFailure,
    BatchLoadResult, ProjectInfo,
};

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
pub fn set_open_project(state: &Workspace, store: LiveStore, dir: PathBuf) {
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
    state.lane_peaks.clear();
    state.release_window_mix();
}

/// Open the default project at startup: shared, swept under the store's lock
/// as an open of a project is (#501), `allow_assets` told the folder, and made
/// the open project. Shared, so a project opened again later finds this store
/// while anything still holds it.
pub fn open_default_project(
    state: &Workspace,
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
/// user opened another project and came back during the turn: `Workspace`
/// holds the other then, but the turn's store is still alive and the
/// registry (`session::live`, reached through `Store::open_shared_status`)
/// hands it out, whichever spelling of the folder the open was given
/// (#566). The folder is read again, as an open does, into the same
/// `Arc<Mutex<Store>>` (`Store::reread_into`, in place, under the lock), and
/// `Workspace` is pointed at it; the agent and every command keep one handle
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
pub fn open_project_with(
    state: &Workspace,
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
    let _ = crate::project::push_recent_in(
        &state.config_dir(),
        crate::project::RecentProject {
            path: path_str.clone(),
            name: meta.name,
            last_opened_at: Some(now),
            missing: false,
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
///   ([`Workspace::release_open_project_if_exclusive`]): the slot's, this
///   function's and the agent's, if the agent was built on it.
///
/// **Lock order**: see the module's doc comment.
pub fn release_replaced_project(state: &Workspace, path: &Path) -> bool {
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
fn open_store(state: &Workspace) -> Result<Arc<std::sync::Mutex<Store>>, CommandError> {
    state.store_handle().ok_or(CommandError::NoSession)
}

/// The open project's folder, or [`CommandError::NoSession`].
pub fn project_dir(state: &Workspace) -> Result<PathBuf, CommandError> {
    let dir = lock_std(&state.project_dir, "project_dir")?;
    dir.clone().ok_or(CommandError::NoSession)
}

/// The head, as hex. `NoSession` with no project open or no head.
pub fn head_hex(state: &Workspace) -> Result<String, CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    Ok(head.to_hex())
}

/// The node named by the hex `id`.
pub fn node(state: &Workspace, id: &str) -> Result<SessionNode, CommandError> {
    let handle = open_store(state)?;
    let node_id =
        session::NodeId::from_hex(id).map_err(|_| CommandError::InvalidNodeId(id.to_owned()))?;
    let store = lock_std(&handle, "store")?;
    asked_node(&store, node_id)
}

/// The node a caller named by `id`, read with the store's lock held: one the
/// store does not have is [`CommandError::UnknownNode`], so the caller's
/// mistake is told apart from a node missing inside the store (#1362).
fn asked_node(store: &Store, id: session::NodeId) -> Result<SessionNode, CommandError> {
    store.get(id).map_err(|e| match e {
        session::Error::NodeNotFound(hex) if hex == id.to_hex() => CommandError::UnknownNode(hex),
        e => e.into(),
    })
}

/// The node at the head and the store's folder, read under one lock (a
/// caller that writes into the folder does so after the lock is let go).
pub fn head_node_and_dir(state: &Workspace) -> Result<(SessionNode, PathBuf), CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    let node = store.get(head)?;
    Ok((node, store.project_dir().to_path_buf()))
}

/// The node at the head, or `None` when no project is open or it has no head:
/// for a reader whose answer to both is an empty one.
pub fn head_node_if_open(state: &Workspace) -> Result<Option<SessionNode>, CommandError> {
    let Some(handle) = state.store_handle() else {
        return Ok(None);
    };
    let store = lock_std(&handle, "store")?;
    let Some(head) = store.head() else {
        return Ok(None);
    };
    Ok(Some(store.get(head)?))
}

/// Every node's header (id, parent, label, time; no state), and the head as
/// hex (`None` when there is none).
pub fn head_nodes(state: &Workspace) -> Result<(Vec<NodeHeader>, Option<String>), CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let nodes = store.list_node_headers()?;
    let head = store.head().map(|id| id.to_hex());
    Ok((nodes, head))
}

/// The annotations (markers and region labels) visible at the head.
pub fn head_annotations(state: &Workspace) -> Result<Vec<session::Annotation>, CommandError> {
    let handle = open_store(state)?;
    let store = lock_std(&handle, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    Ok(store.annotations_for(head)?)
}

/// The path the user has taken through the project's nodes. Reads files, and
/// takes no store lock: only the folder's slot, for an instant.
pub fn trail(state: &Workspace) -> Result<session::trail::HeadTrail, CommandError> {
    let dir = project_dir(state)?;
    Ok(session::trail::read_trail(&dir))
}

// ---------------------------------------------------------------------------
// Edits and head moves (stage 3). Each locks the store, then (a tool) the
// dispatcher; none takes the `store` or `project_dir` slot
// itself, except the identity check of `run_track_tool_at_project`.
// ---------------------------------------------------------------------------

/// Invoke `tool` with `args` and return the new session head.
///
/// The store and dispatcher locks are taken together and
/// dropped together, matching `open_multiple`: a tool needs both
/// for the duration of one call, and the head has to be read while the
/// store lock is still held or another caller could append in between.
pub fn run_track_tool(state: &Workspace, tool: &str, args: serde_json::Value) -> CmdResult<String> {
    run_track_tool_at(state, tool, args, None).map_err(|e| match e {
        ApplyError::Failed(message) => message,
        // Only a caller that asked for a head can be told this.
        ApplyError::HeadMoved => "the session changed before the edit was made".to_string(),
    })
}

/// Why [`run_track_tool_at`] did not make its edit.
#[derive(Debug, PartialEq, Eq)]
pub enum ApplyError {
    /// The head or project was not the one the caller named; nothing changed.
    HeadMoved,
    /// The tool refused, or failed; the text is what the window shows.
    Failed(String),
}

/// [`run_track_tool`] that makes its edit only if the head, read under the
/// same hold of the store's lock the tool then runs in, is `expected`
/// (when one is given).
///
/// A caller that prepared something against one head (a punch-in's take,
/// recorded against the mix the performer heard) cannot check the head and
/// then call [`run_track_tool`]: an edit by the user, or an off-lock tool's
/// commit, can land between the two reads, and the edit would go onto a
/// session it was not made for. Here there is no between.
pub fn run_track_tool_at(
    state: &Workspace,
    tool: &str,
    args: serde_json::Value,
    expected: Option<NodeId>,
) -> Result<String, ApplyError> {
    run_tool_at(state, tool, args, expected, None)
}

/// Apply a punch to the store and head it was recorded on, provided that
/// store is still open at the identity check. A later switch cannot redirect
/// dispatch, which stays on the captured store.
pub fn run_track_tool_at_project(
    state: &Workspace,
    tool: &str,
    args: serde_json::Value,
    expected_store: &std::sync::Weak<Mutex<Store>>,
    expected_head: NodeId,
) -> Result<String, ApplyError> {
    let captured = expected_store.upgrade().ok_or(ApplyError::HeadMoved)?;
    run_tool_at(state, tool, args, Some(expected_head), Some(&captured))
}

fn run_tool_at(
    state: &Workspace,
    tool: &str,
    args: serde_json::Value,
    expected: Option<NodeId>,
    expected_store: Option<&Arc<Mutex<Store>>>,
) -> Result<String, ApplyError> {
    let failed = |m: String| ApplyError::Failed(m);
    let store_arc = match expected_store {
        Some(store) => Arc::clone(store),
        None => open_store(state).map_err(|e| failed(e.to_string()))?,
    };
    let head_hex = {
        let mut store = lock_std(&store_arc, "store").map_err(|e| failed(e.to_string()))?;
        // Store before slot, matching `release_replaced_project`. Once the
        // identity check passes, dispatch stays on this captured store even
        // if another project opens; release the global slot before waiting
        // for the dispatcher.
        if let Some(want) = expected_store {
            let slot = lock_std(&state.store, "store slot").map_err(|e| failed(e.to_string()))?;
            if !slot
                .as_ref()
                .is_some_and(|live| Arc::ptr_eq(live.as_arc(), want))
            {
                return Err(ApplyError::HeadMoved);
            }
        }
        if let Some(want) = expected {
            if store.head() != Some(want) {
                return Err(ApplyError::HeadMoved);
            }
        }
        let dispatcher =
            lock_std(&state.dispatcher, "dispatcher").map_err(|e| failed(e.to_string()))?;
        let mut clipboard: Option<tools::Clipboard> = None;
        let mut ctx = tools::ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        // A tool that fails validation returns `ToolResult::Error`
        // rather than `Err` — that is the dispatcher contract, and it
        // is where "track index 7 out of range" comes from. Surfacing
        // it as a command error is what puts the message in front of
        // the user instead of silently reporting the unchanged head.
        match dispatcher.invoke(tool, args, &mut ctx).map_err(|e| {
            failed(CommandError::InvalidTrackControl(format!("{tool}: {e}")).to_string())
        })? {
            tools::ToolResult::Ok(_) => {}
            // The tool's own sentence is written for the user; a prefix
            // naming the error kind only got in its way (#1365).
            tools::ToolResult::Error(msg) => return Err(failed(msg)),
        }
        store.head().map(|id| id.to_hex())
    };
    head_hex.ok_or_else(|| failed(CommandError::NoSession.to_string()))
}

pub fn add_marker(state: &Workspace, time: f64, name: String) -> Result<String, CommandError> {
    // A marker outside the timeline cannot be rendered, selected or
    // removed — it is simply stuck in the session. The ruler used to
    // send negative times for a click on its sidebar spacer; that is
    // fixed, but the command should not have accepted them either.
    //
    // The rule is `session::check_marker_time`, the one the agent's
    // marker tools (#766) apply too.
    session::check_marker_time(time).map_err(CommandError::InvalidMarker)?;
    // The name rule the agent's marker tools apply too (#1280).
    tools::tool::markers::check_name(&name).map_err(CommandError::InvalidMarker)?;
    let store_arc = state.store_handle().ok_or(CommandError::NoSession)?;
    let mut store = lock_std(&*store_arc, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    let annotation = session::Annotation {
        id: session::AnnotationId::new(),
        name: name.clone(),
        kind: session::AnnotationKind::Marker { time_sec: time },
    };
    // `Store::add_annotation`, with the server's label cap checked before
    // the append (#1351): the ruler's add-label path appends no node through
    // a tool, so it would otherwise skip the cap the agent's tools obey.
    let mut node = store.get(head).map_err(CommandError::from)?;
    node.state.annotations.push(annotation);
    tools::admit_project_state(&store, &mut node.state).map_err(CommandError::EditFailed)?;
    let new_head = store.append(node).map_err(CommandError::from)?;
    Ok(new_head.to_hex())
}

pub fn remove_marker(state: &Workspace, id: String) -> Result<String, CommandError> {
    let annotation_id = session::AnnotationId(
        uuid::Uuid::parse_str(&id).map_err(|e| CommandError::InvalidNodeId(e.to_string()))?,
    );
    let store_arc = state.store_handle().ok_or(CommandError::NoSession)?;
    let mut store = lock_std(&*store_arc, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    let new_head = store
        .remove_annotation(head, annotation_id)
        .map_err(CommandError::from)?;
    Ok(new_head.to_hex())
}

pub fn update_marker(
    state: &Workspace,
    id: String,
    name: Option<String>,
    time: Option<f64>,
    start: Option<f64>,
    end: Option<f64>,
) -> Result<String, CommandError> {
    let annotation_id = session::AnnotationId(
        uuid::Uuid::parse_str(&id).map_err(|e| CommandError::InvalidNodeId(e.to_string()))?,
    );

    // The shape rules (a marker or a region, not both; a time that is a
    // place on the timeline; edges that make a region) are
    // `session::AnnotationEdit`'s, shared with the agent's `edit_markers`
    // (#766). The lane always sends both edges, so a lone one is a caller
    // bug and is refused here, where the tool allows it to resize a region.
    let edit = session::AnnotationEdit {
        name,
        time,
        start,
        end,
    };
    edit.validate().map_err(CommandError::InvalidMarker)?;
    if let Some(name) = &edit.name {
        tools::tool::markers::check_name(name).map_err(CommandError::InvalidMarker)?;
    }
    if start.is_some() != end.is_some() {
        return Err(CommandError::InvalidMarker(
            "a region needs both `start` and `end`".into(),
        ));
    }

    let store_arc = state.store_handle().ok_or(CommandError::NoSession)?;
    let mut store = lock_std(&*store_arc, "store")?;
    let head = store.head().ok_or(CommandError::NoSession)?;
    // A drag names one time. A marker goes there; a region goes there
    // with its length, so its end is not dropped (it used to come back a
    // point marker, and `export_labels` then wrote a label the user never
    // made). A label that is not there is left for `update_annotation` to
    // ignore, as before.
    let kind = match store
        .annotations_for(head)
        .map_err(CommandError::from)?
        .iter()
        .find(|a| a.id == annotation_id)
    {
        Some(existing) => edit
            .resolve(&existing.kind)
            .map_err(CommandError::InvalidMarker)?,
        None => None,
    };
    let session::AnnotationEdit { name, .. } = edit;
    let new_head = store
        .update_annotation(head, annotation_id, name, kind)
        .map_err(CommandError::from)?;
    Ok(new_head.to_hex())
}

pub fn rename_node(state: &Workspace, node_id: &str, label: String) -> Result<(), CommandError> {
    let id = session::NodeId::from_hex(node_id)
        .map_err(|_| CommandError::InvalidNodeId(node_id.to_owned()))?;
    let label_opt = if label.trim().is_empty() {
        None
    } else {
        Some(label)
    };
    let store_arc = state.store_handle().ok_or(CommandError::NoSession)?;
    let mut store = lock_std(&*store_arc, "store")?;
    asked_node(&store, id)?;
    store.set_label(id, label_opt).map_err(CommandError::from)?;
    Ok(())
}

/// Move the head to `node_id` (hex): undo, redo and the history view's "Set as
/// head". The node's audio is put back first if a sweep removed it (#98), and
/// the move is refused if that cannot be done. Locks the store alone.
pub fn set_head_to(state: &Workspace, node_id: &str) -> Result<String, CommandError> {
    let id = session::NodeId::from_hex(node_id)
        .map_err(|_| CommandError::InvalidNodeId(node_id.to_owned()))?;
    let handle = open_store(state)?;
    let mut store = lock_std(&handle, "store")?;
    asked_node(&store, id)?;
    move_head(&mut store, id)?;
    Ok(id.to_hex())
}

/// [`set_head_to`] for Accept B: the compare's B node becomes the head. The
/// project is checked before the id, so the answers for a bad id with no
/// project open stay what they were.
pub fn accept_head(state: &Workspace, node_id: &str) -> Result<String, CommandError> {
    let handle = open_store(state)?;
    let id = session::NodeId::from_hex(node_id)
        .map_err(|_| CommandError::InvalidNodeId(node_id.to_owned()))?;
    let mut store = lock_std(&handle, "store")?;
    asked_node(&store, id)?;
    move_head(&mut store, id)?;
    Ok(id.to_hex())
}

/// Undo and the history view land on older nodes, whose audio a sweep may
/// have removed. The head's audio is always on disk; this keeps it so, and
/// refuses the move if it cannot. Called with the store's lock held.
fn move_head(store: &mut Store, id: session::NodeId) -> Result<(), CommandError> {
    tools::rederive::materialize(store, id).map_err(CommandError::MissingAudio)?;
    store.set_head(id)?;
    Ok(())
}

/// Append the template's state as a node on the head (the new head's hex).
pub fn append_template(
    state: &Workspace,
    name: &str,
    mut session_state: session::SessionState,
) -> Result<String, CommandError> {
    let handle = open_store(state)?;
    let mut store = lock_std(&handle, "store")?;
    // On a server, a template past a project cap is refused like any edit
    // (#1351); the desktop has no caps.
    tools::admit_project_state(&store, &mut session_state).map_err(CommandError::EditFailed)?;
    let node = SessionNode {
        id: session::NodeId([0u8; 32]),
        parent: store.head(),
        created_at: chrono::Utc::now(),
        label: Some(format!("Template: {name}")),
        reasoning: None,
        state: session_state,
        op: None,
    };
    Ok(store.append(node)?.to_hex())
}

/// Save As: copy the project into `dest` and continue in the copy. Answers
/// what the copy did and left behind (`project::copy_project`).
///
/// Leaving the original open would make Save As a backup button, which is a
/// different feature with a different name. The copy waits for the store's
/// lock only while the history is copied; the audio is copied with it free.
/// The store is let go before the copy is opened, which takes it again for
/// the sweep (see [`open_project_with`]).
pub fn save_as(
    state: &Workspace,
    dest: PathBuf,
) -> Result<crate::project::CopyReport, CommandError> {
    let src = project_dir(state)?;
    if !dest.is_absolute() {
        return Err(CommandError::InvalidPath(format!(
            "expected absolute path, got `{}`",
            dest.display()
        )));
    }
    if dest == src {
        return Err(CommandError::InvalidPath(
            "that is where the project already is".into(),
        ));
    }
    let handle = open_store(state)?;
    let report = crate::project::copy_project(&handle, &dest).map_err(CommandError::Io)?;
    drop(handle);
    open_project_with(state, dest, sweep_orphaned_audio_listed)?;
    Ok(report)
}

/// Load `paths` through the `load` tool, one file at a time: a track and a node
/// each, with a file the tool refuses reported and the rest loaded.
/// `batch_load`'s command documents the answer.
///
/// The store and the dispatcher are taken for one file's call and
/// let go before the next file.
pub fn load_files(state: &Workspace, paths: &[String]) -> CmdResult<BatchLoadResult> {
    load_files_named(state, paths, None)
}

/// [`load_files`] with a name for each new track: `names[i]` names the track
/// `paths[i]` makes (blank means the file's name). The window names a
/// recorded take this way (#1201), because the take is stored under the
/// hash of its bytes. `names`, when given, has one entry per path.
pub fn load_files_named(
    state: &Workspace,
    paths: &[String],
    names: Option<&[String]>,
) -> CmdResult<BatchLoadResult> {
    if paths.is_empty() {
        return Err("no files provided".into());
    }
    if let Some(names) = names {
        if names.len() != paths.len() {
            return Err(format!(
                "{} names for {} files: give one name per file, or none",
                names.len(),
                paths.len()
            ));
        }
        // Every name is checked before the first file loads, so a bad one
        // refuses the batch instead of leaving it half loaded (#1264).
        // Blank still means "use the file's name".
        for (i, name) in names.iter().enumerate() {
            if !name.trim().is_empty() {
                tools::names::checked_name("the track name", name)
                    .map_err(|e| format!("name {} of {}: {e}", i + 1, names.len()))?;
            }
        }
    }

    let store_handle = open_store(state)?;
    let mut loaded = 0usize;
    let mut failures = Vec::new();
    let mut warnings = Vec::new();

    for (i, path) in paths.iter().enumerate() {
        let args = match names.map(|n| n[i].trim()).filter(|n| !n.is_empty()) {
            Some(name) => serde_json::json!({ "path": path, "name": name }),
            None => serde_json::json!({ "path": path }),
        };

        // Acquire store, and dispatcher in separate scopes so we
        // don't hold all three locks simultaneously (avoids double-borrow
        // panics and keeps the lock windows narrow).
        let outcome = {
            let mut store = lock_std(&store_handle, "store")?;
            let dispatcher = lock_std(&state.dispatcher, "dispatcher")?;

            // The clipboard is not used by `load` but `ToolContext` requires
            // it. A local `None` suffices.
            let mut clipboard: Option<tools::Clipboard> = None;
            let mut ctx = tools::ToolContext {
                store: &mut store,
                user_message: "",
                clipboard: &mut clipboard,
                allowed_tools: None,
            };

            dispatcher
                .invoke("load", args, &mut ctx)
                .map_err(|e| format!("load tool error: {e}"))?
        };

        match outcome {
            tools::ToolResult::Ok(out) => {
                loaded += 1;
                // Audio of the file the decoder had to leave out (#1460).
                let name = Path::new(path)
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                for w in out["warnings"].as_array().into_iter().flatten() {
                    if let Some(w) = w.as_str() {
                        warnings.push(format!("{name}: {w}"));
                    }
                }
            }
            tools::ToolResult::Error(error) => failures.push(BatchLoadFailure {
                path: path.clone(),
                error,
            }),
        }
    }

    // The head is read once, after the last file, so it is the session's
    // real head whatever mix of files loaded — `None` only when nothing
    // ever has.
    let last_node_id = lock_std(&store_handle, "store")?
        .head()
        .map(|id| id.to_hex());

    Ok(BatchLoadResult {
        tracks_loaded: loaded,
        last_node_id,
        failures,
        warnings,
    })
}

// ---------------------------------------------------------------------------
// Renders (stage 4). Each goes through `tools::render::node`, which takes the
// store's lock and then a render permit, apart; the window's mix
// and the compare's holds are taken alone.
// ---------------------------------------------------------------------------

/// A render's failure as the window shows it: the text each command showed
/// before the render moved into `tools::render`.
pub fn render_error(e: tools::render::Error) -> String {
    use tools::render::Error;
    match e {
        Error::Node(e) => CommandError::Session(e).to_string(),
        Error::Render(e) => CommandError::Engine(e).to_string(),
        Error::Cache { source, .. } => CommandError::Io(source).to_string(),
        // The text is already the one the window shows: a poisoned lock, a
        // refused destination (#653), audio that could not be rebuilt.
        other => other.to_string(),
    }
}

/// `path` as the string the window feeds to `convertFileSrc`.
fn utf8_path(path: &Path, what: &str) -> Result<String, CommandError> {
    path.to_str()
        .map(str::to_owned)
        // The server's own render path, not the caller's: a fault (#1362).
        .ok_or_else(|| CommandError::RenderFailed(format!("{what}'s path is not valid UTF-8")))
}

/// The window's render of `node`: its whole mix, in the project's preview
/// cache, rendered into it first if it is not there. Answers the path the
/// transport plays.
///
/// The entry it returns is the one the window plays, so it is held out of the
/// cache's eviction, and outside its cap, until the window's next
/// `render_preview` replaces it or the project changes (#607). The timeline
/// reads the file again whenever it mounts (a switch to the Graph or
/// Transcript tab and back), and a render made meanwhile (the agent's, an
/// audition, a graph preview) must not have evicted it. The hold is taken
/// before the entry is looked up, and kept only once the render has worked:
/// a render that fails changes nothing the window shows, so the mix before
/// it stays held. The agent's tools render into the same cache without
/// holding anything and never touch this slot (`Workspace::window_mix`).
pub fn render_preview(state: &Workspace, node: &str) -> CmdResult<String> {
    let store_handle = open_store(state)?;
    let node_id =
        NodeId::from_hex(node).map_err(|_| CommandError::InvalidNodeId(node.to_owned()))?;

    // Cached under `<project>/.audiograph/previews/`, keyed by node id.
    // The id is a hash of the session state, so undo and redo land back
    // on renders that already exist instead of paying for the mix again
    // — which is the difference between an editor that feels live and
    // one that goes quiet after every edit. The hold is taken before the
    // entry is looked up (`tools::render::node`).
    let rendered = tools::render::node(
        &*store_handle,
        tools::render::Request {
            node: node_id,
            span: tools::render::Span::Whole,
            target: tools::render::Target::Cache {
                hold: true,
                verify: false,
            },
        },
    )
    .map_err(render_error)?;
    let path = utf8_path(&rendered.path, "the preview")?;
    // Replaces the hold on the mix played before, taken above first so
    // a render of the same node never leaves it unheld. The slot is
    // locked alone, and the old hold is dropped (which evicts) after.
    debug_assert!(rendered.hold.is_some());
    if let Some(hold) = rendered.hold {
        let previous = lock_std(&state.window_mix, "window_mix")?.replace(hold);
        drop(previous);
    }
    Ok(path)
}

/// Pre-render both A and B nodes so the window's A/B toggle is gapless, and
/// answer `{ "a_path", "b_path", "a_warnings", "b_warnings", "compare_id" }`.
///
/// Each side is the project's preview cache entry for its node, rendered
/// only if it is not there already (#575); both are held out of the cache's
/// eviction, from before they are looked up until [`end_compare`] (or the
/// next compare) lets them go. The compare keeps its own holds
/// (`Workspace::compare`, a leaf taken alone), so the renders ask for none.
/// Starting a compare ends the one before: the window has one bar.
pub fn prepare_compare(state: &Workspace, a: &str, b: &str) -> CmdResult<serde_json::Value> {
    let store_handle = open_store(state)?;

    let a_id = NodeId::from_hex(a).map_err(|_| CommandError::InvalidNodeId(a.to_owned()))?;
    let b_id = NodeId::from_hex(b).map_err(|_| CommandError::InvalidNodeId(b.to_owned()))?;

    // Both nodes are read before anything is held or begun, so a node
    // that is not there leaves the open compare as it was.
    let project_dir = {
        let store = lock_std(&store_handle, "store")?;
        asked_node(&store, a_id)?;
        asked_node(&store, b_id)?;
        store.project_dir().to_path_buf()
    };

    // Held before either is looked up, so that rendering B, or anything
    // else rendering meanwhile, cannot evict A from under the bar; and
    // before the compare open until now is ended, since letting that go
    // evicts down to the cap, and the two may share a side (the head).
    let cache = tools::PreviewCache::new(&project_dir);
    let sides = vec![cache.hold(a_id), cache.hold(b_id)];
    // Ends whatever compare was open, even if this one then fails to
    // render: the bar has moved on from it.
    let compare_id = lock_std(&state.compare, "compare")?.begin();
    let side = |node| {
        tools::render::node(
            &*store_handle,
            tools::render::Request {
                node,
                span: tools::render::Span::Whole,
                target: tools::render::Target::Cache {
                    hold: false,
                    verify: false,
                },
            },
        )
        .map_err(render_error)
    };
    let a_side = side(a_id)?;
    let b_side = side(b_id)?;
    let a_path = utf8_path(&a_side.path, "the A side")?;
    let b_path = utf8_path(&b_side.path, "the B side")?;
    let a_warnings = render_warnings(&a_side.left_out);
    let b_warnings = render_warnings(&b_side.left_out);

    lock_std(&state.compare, "compare")?.open(compare_id, sides);

    Ok(serde_json::json!({
        "a_path": a_path,
        "b_path": b_path,
        "a_warnings": a_warnings,
        "b_warnings": b_warnings,
        "compare_id": compare_id,
    }))
}

/// The A/B bar for compare `compare_id` has closed: its two renders are
/// ordinary preview-cache entries again (#575), and the cache is evicted
/// back under its cap now. Ending a compare that is not the open one, because
/// a newer one has started since, changes nothing.
///
/// Letting a pair go evicts files, so a command calls this on the blocking
/// pool. It takes the compare's lock alone.
pub fn end_compare(state: &Workspace, compare_id: u64) -> CmdResult<()> {
    lock_std(&state.compare, "compare")?.end(compare_id);
    Ok(())
}

/// Seconds → the frame range `render_to_wav` takes.
///
/// The conversion lives here rather than inline in the render so a test can
/// call the same code the export runs. The `as u64` cast saturates: a
/// negative second becomes frame 0 rather than wrapping to an enormous
/// positive, which matters because nothing on the path from the timeline down
/// validates the range.
fn selection_frames(start_sec: f64, end_sec: f64, sample_rate: u32) -> audio_engine::TimeRange {
    audio_engine::TimeRange {
        start_frame: (start_sec * sample_rate as f64) as u64,
        end_frame: (end_sec * sample_rate as f64) as u64,
    }
}

/// Export a user-defined selection (`start_sec` … `end_sec`) of the node
/// `node_id` to `out_path` as a 16-bit PCM WAV. Frame conversion is done here
/// (seconds × sample_rate) so the window never has to know the session's
/// sample rate.
///
/// The answer carries `warnings`: the stored effects the file was written
/// without, the same list `get_render_warnings` gives for the node.
pub fn render_range(
    state: &Workspace,
    node_id: String,
    start_sec: f64,
    end_sec: f64,
    out_path: String,
) -> CmdResult<serde_json::Value> {
    let id = NodeId::from_hex(&node_id)
        .map_err(|_| CommandError::InvalidNodeId(node_id.clone()).to_string())?;
    let out = PathBuf::from(&out_path);

    let store_handle = state
        .store_handle()
        .ok_or_else(|| CommandError::NoSession.to_string())?;

    // Read first for the session's rate, which turns the seconds into
    // frames.
    let session_node = {
        let store = lock_std(&store_handle, "store").map_err(|e| e.to_string())?;
        store
            .get(id)
            .map_err(|e| CommandError::Session(e).to_string())?
    };

    let sample_rate = session_node.state.sample_rate;
    let range = selection_frames(start_sec, end_sec, sample_rate);

    // The save dialog will offer the recording the session plays from, and
    // writing a render onto it truncates it before it is read (#653):
    // `render::node` refuses it, and the window shows the message as the
    // export's error.
    let rendered = tools::render::node(
        &*store_handle,
        tools::render::Request {
            node: id,
            span: tools::render::Span::Frames(range),
            target: tools::render::Target::File {
                path: &out,
                destination: &out,
            },
        },
    )
    .map_err(render_error)?;
    debug_assert!(rendered.audio.is_some());
    let report = rendered.audio.unwrap_or_default();

    Ok(serde_json::json!({
        "path": out_path,
        "frames_written": report.frames,
        "sample_rate": report.sample_rate,
        "channels": report.channels,
        "peak_dbfs": report.peak_dbfs,
        "summary": format!(
            "Exported selection ({:.2}s–{:.2}s) → {}",
            start_sec, end_sec, out_path
        ),
        // What the file was written without (#532): `get_render_warnings`'
        // list for this node, `[]` when nothing was left out.
        "warnings": render_warnings(&rendered.left_out),
    }))
}

#[cfg(test)]
mod tests {
    //! The open path without Tauri `State`: an `Workspace` and a folder.

    use super::*;
    use tempfile::tempdir;

    fn open(state: &Workspace, dir: &Path) -> Result<ProjectInfo, CommandError> {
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
        let state = Workspace::new();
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
        let state = Workspace::new();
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
        let state = Workspace::new();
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
        let state = Workspace::new();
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
        let state = Workspace::new();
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
        let state = Workspace::new();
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
    fn append_node(state: &Workspace) -> String {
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
        let state = Workspace::new();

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
    /// holding the store it answers once the tool lets go, and the
    /// dispatcher's lock is free to take meanwhile.
    #[test]
    fn a_read_waits_only_on_the_store_lock() {
        let tmp = tempdir().unwrap();
        let dir = open_dir(tmp.path(), "p");
        let state = Arc::new(Workspace::new());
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
        assert!(state.dispatcher.try_lock().is_ok());
        drop(held);
        assert!(reader.join().unwrap().is_ok());
    }

    // -----------------------------------------------------------------------
    // Edits and head moves (stage 3)
    // -----------------------------------------------------------------------

    fn opened(name: &str) -> (tempfile::TempDir, PathBuf, Arc<Workspace>) {
        let tmp = tempdir().unwrap();
        let dir = open_dir(tmp.path(), name);
        let state = Arc::new(Workspace::new());
        open(&state, &dir).unwrap();
        (tmp, dir, state)
    }

    fn head_of(state: &Workspace) -> Option<session::NodeId> {
        state.store_handle().unwrap().lock().unwrap().head()
    }

    fn node_count(state: &Workspace) -> usize {
        state
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .list_nodes()
            .unwrap()
            .len()
    }

    /// #1280: the window's label commands hold a name to the rule the
    /// agent's marker tools use: one line of at most 200 characters. A
    /// refusal writes no node.
    #[test]
    fn a_label_name_is_one_short_line_from_the_window_too() {
        let (_tmp, _dir, state) = opened("p");
        append_node(&state);
        let id = {
            add_marker(&state, 1.0, "intro".into()).unwrap();
            let store = state.store_handle().unwrap();
            let store = store.lock().unwrap();
            let head = store.head().unwrap();
            store.annotations_for(head).unwrap()[0].id.0.to_string()
        };
        let nodes = node_count(&state);
        for bad in [
            "x".repeat(session::MAX_NAME_CHARS + 1),
            "two\nlines".to_string(),
            "a\u{0}b".to_string(),
        ] {
            assert!(
                matches!(
                    add_marker(&state, 2.0, bad.clone()),
                    Err(CommandError::InvalidMarker(_))
                ),
                "add {bad:?}"
            );
            assert!(
                matches!(
                    update_marker(&state, id.clone(), Some(bad.clone()), None, None, None),
                    Err(CommandError::InvalidMarker(_))
                ),
                "rename {bad:?}"
            );
        }
        assert_eq!(node_count(&state), nodes, "a refusal writes no node");
        add_marker(&state, 2.0, "é".repeat(session::MAX_NAME_CHARS)).unwrap();
    }

    /// #1351: on a server the ruler's add-label command obeys the project's
    /// label cap, as the agent's marker tools do; the desktop has none.
    #[test]
    fn the_window_adds_no_label_past_the_server_cap() {
        let (_tmp, _dir, state) = opened("p");
        append_node(&state);
        {
            let handle = state.store_handle().unwrap();
            let mut store = handle.lock().unwrap();
            let mut node = store.get(store.head().unwrap()).unwrap();
            node.state.annotations = (0..tools::SERVER_MAX_LABELS)
                .map(|i| session::Annotation {
                    id: session::AnnotationId::new(),
                    name: format!("m{i}"),
                    kind: session::AnnotationKind::Marker { time_sec: 0.0 },
                })
                .collect();
            store.append(node).unwrap();
        }
        let nodes = node_count(&state);
        let refused = tools::with_project_limits(|| add_marker(&state, 1.0, "over".into()));
        match refused {
            // EditFailed, the refusal every capped edit gives: the server
            // answers it 422 (InvalidMarker would be a 500).
            Err(CommandError::EditFailed(reason)) => {
                assert!(reason.contains("at most 5000 labels"), "{reason}")
            }
            other => panic!("expected the label cap, got {other:?}"),
        }
        assert_eq!(node_count(&state), nodes, "a refusal writes no node");
        add_marker(&state, 1.0, "desktop".into()).expect("the desktop has no cap");
    }

    /// An edit tool appends one node and moves the head to it; a refused
    /// call changes nothing; a caller that names a stale head is told so.
    #[test]
    fn an_edit_appends_a_node_and_moves_the_head() {
        let (_tmp, _dir, state) = opened("p");
        assert!(run_track_tool(&Workspace::new(), "set_sync_lock", serde_json::json!({})).is_err());
        let first = append_node(&state);
        let (before, nodes) = (head_of(&state).unwrap(), node_count(&state));

        let new_head = run_track_tool(
            &state,
            "set_sync_lock",
            serde_json::json!({"enabled": true}),
        )
        .unwrap();
        assert_ne!(new_head, first);
        assert_eq!(head_of(&state).unwrap().to_hex(), new_head);
        assert_eq!(node_count(&state), nodes + 1);

        // A tool that refuses is an error, and leaves the store as it was.
        assert!(run_track_tool(&state, "no_such_tool", serde_json::json!({})).is_err());
        assert_eq!(head_of(&state).unwrap().to_hex(), new_head);
        assert_eq!(node_count(&state), nodes + 1);

        // The edit was prepared against `before`, which is no longer the head.
        let stale = run_track_tool_at(
            &state,
            "set_sync_lock",
            serde_json::json!({"enabled": false}),
            Some(before),
        );
        assert_eq!(stale, Err(ApplyError::HeadMoved));
        assert_eq!(node_count(&state), nodes + 1);
    }

    /// The store the edit was prepared on is the one it lands on, and a
    /// project switched to meanwhile is refused (`HeadMoved`), not edited.
    #[test]
    fn an_edit_at_a_project_is_refused_once_another_is_open() {
        let (tmp, _dir, state) = opened("a");
        append_node(&state);
        let head = head_of(&state).unwrap();
        let captured = Arc::downgrade(&state.store_handle().unwrap());
        let args = || serde_json::json!({"enabled": true});

        assert!(
            run_track_tool_at_project(&state, "set_sync_lock", args(), &captured, head).is_ok()
        );
        let head = head_of(&state).unwrap();

        let b = open_dir(tmp.path(), "b");
        open(&state, &b).unwrap();
        assert_eq!(
            run_track_tool_at_project(&state, "set_sync_lock", args(), &captured, head),
            Err(ApplyError::HeadMoved)
        );
    }

    /// The markers, rename and template append each add one node to the open
    /// project, and refuse with no project open.
    #[test]
    fn the_store_edits_append_a_node_each() {
        let (_tmp, _dir, state) = opened("p");
        let none = Workspace::new();
        assert!(matches!(
            add_marker(&none, 1.0, "x".into()),
            Err(CommandError::NoSession)
        ));
        assert!(matches!(
            rename_node(&none, &"0".repeat(64), "x".into()),
            Err(CommandError::NoSession)
        ));
        let first = append_node(&state);

        let n = node_count(&state);
        let added = add_marker(&state, 1.5, "intro".into()).unwrap();
        assert_eq!(node_count(&state), n + 1);
        assert_eq!(head_hex(&state).unwrap(), added);
        let id = head_annotations(&state).unwrap()[0].id.0.to_string();

        let moved = update_marker(&state, id.clone(), None, Some(2.5), None, None).unwrap();
        assert_ne!(moved, added);
        let removed = remove_marker(&state, id).unwrap();
        assert_ne!(removed, moved);
        // Node ids hash state, so taking the marker away is the first node
        // again, not a third new one.
        assert_eq!(removed, first);
        assert!(head_annotations(&state).unwrap().is_empty());
        assert_eq!(node_count(&state), n + 2);

        // A label is no new node: it names one.
        rename_node(&state, &first, "first".into()).unwrap();
        assert_eq!(node_count(&state), n + 2);
        assert_eq!(
            node(&state, &first).unwrap().label.as_deref(),
            Some("first")
        );
        assert!(matches!(
            add_marker(&state, -1.0, "x".into()),
            Err(CommandError::InvalidMarker(_))
        ));

        // A state of its own: one the project already has is its node again.
        let mut template = node(&state, &first).unwrap().state;
        template.sample_rate = 44_100;
        let appended = append_template(&state, "Podcast", template).unwrap();
        assert_eq!(head_hex(&state).unwrap(), appended);
        assert_eq!(
            node(&state, &appended).unwrap().label.as_deref(),
            Some("Template: Podcast")
        );
    }

    /// `set_head_to` is what undo and redo call: back along the nodes and
    /// forward again, the same ids out as in; a bad id or no project is an
    /// error and moves nothing.
    #[test]
    fn set_head_to_walks_back_and_forward() {
        let (_tmp, _dir, state) = opened("p");
        let one = append_node(&state);
        let two = add_marker(&state, 1.0, "two".into()).unwrap();
        let three = add_marker(&state, 2.0, "three".into()).unwrap();

        assert_eq!(set_head_to(&state, &two).unwrap(), two);
        assert_eq!(head_hex(&state).unwrap(), two);
        assert_eq!(set_head_to(&state, &one).unwrap(), one);
        assert!(head_annotations(&state).unwrap().is_empty());
        assert_eq!(set_head_to(&state, &three).unwrap(), three);
        assert_eq!(head_annotations(&state).unwrap().len(), 2);

        assert!(matches!(
            set_head_to(&state, "not hex"),
            Err(CommandError::InvalidNodeId(_))
        ));
        assert!(matches!(
            set_head_to(&state, &"0".repeat(64)),
            Err(CommandError::UnknownNode(_))
        ));
        assert_eq!(head_hex(&state).unwrap(), three);
        assert!(matches!(
            set_head_to(&Workspace::new(), &one),
            Err(CommandError::NoSession)
        ));

        // Accept B is the same move; its bad id is its own error.
        assert_eq!(accept_head(&state, &one).unwrap(), one);
        assert!(matches!(
            accept_head(&state, "not hex"),
            Err(CommandError::InvalidNodeId(_))
        ));
        assert!(matches!(
            accept_head(&Workspace::new(), "not hex"),
            Err(CommandError::NoSession)
        ));
    }

    /// Save As copies the history, continues in the copy, and refuses a
    /// destination that is not absolute or is where the project already is.
    #[test]
    fn save_as_copies_the_project_and_continues_in_the_copy() {
        let (tmp, dir, state) = opened("p");
        let head = append_node(&state);

        assert!(matches!(
            save_as(&state, PathBuf::from("rel/dir")),
            Err(CommandError::InvalidPath(_))
        ));
        assert!(matches!(
            save_as(&state, dir.clone()),
            Err(CommandError::InvalidPath(_))
        ));
        assert!(matches!(
            save_as(&Workspace::new(), tmp.path().join("x")),
            Err(CommandError::NoSession)
        ));

        let original = state.store_handle().unwrap();
        let dest = tmp.path().join("copy");
        save_as(&state, dest.clone()).unwrap();

        assert_eq!(project_dir(&state).unwrap(), dest);
        assert!(!Arc::ptr_eq(&original, &state.store_handle().unwrap()));
        assert_eq!(head_hex(&state).unwrap(), head);
        assert!(dest.join(".audiograph").exists());
    }

    /// An edit waits for the store, and for nothing else before it has it:
    /// the dispatcher stays free while a tool holds the store. Once it has
    /// the store it takes the dispatcher and waits for it with the store held
    /// (store, then dispatcher, never the reverse), and the window's slots
    /// stay free throughout.
    #[test]
    fn an_edit_takes_the_store_then_the_dispatcher_and_never_a_slot_while_waiting() {
        let (_tmp, _dir, state) = opened("p");
        append_node(&state);
        let handle = state.store_handle().unwrap();
        let edit = |state: &Arc<Workspace>| {
            let state = Arc::clone(state);
            std::thread::spawn(move || {
                run_track_tool(
                    &state,
                    "set_sync_lock",
                    serde_json::json!({"enabled": true}),
                )
            })
        };
        let wait = || std::thread::sleep(std::time::Duration::from_millis(100));

        // A tool holds the store: the edit waits, the others are free.
        let held = handle.lock().unwrap();
        let waiting = edit(&state);
        wait();
        assert!(
            !waiting.is_finished(),
            "the edit did not wait for the store"
        );
        assert!(state.dispatcher.try_lock().is_ok());
        assert!(state.store.try_lock().is_ok());
        assert!(state.project_dir.try_lock().is_ok());
        drop(held);
        assert!(waiting.join().unwrap().is_ok());

        // The dispatcher is held: the edit takes the store first and waits on
        // the dispatcher holding it; no slot is held.
        let dispatcher = state.dispatcher.lock().unwrap();
        let waiting = edit(&state);
        wait();
        assert!(
            !waiting.is_finished(),
            "the edit did not wait for the dispatcher"
        );
        assert!(
            handle.try_lock().is_err(),
            "the edit did not hold the store"
        );
        assert!(state.store.try_lock().is_ok());
        assert!(state.project_dir.try_lock().is_ok());
        drop(dispatcher);
        assert!(waiting.join().unwrap().is_ok());
    }

    /// A head move, a marker and Save As's copy wait only on the store's
    /// lock, as a read does.
    #[test]
    fn a_head_move_waits_only_on_the_store_lock() {
        let (_tmp, _dir, state) = opened("p");
        let one = append_node(&state);
        add_marker(&state, 1.0, "m".into()).unwrap();
        let handle = state.store_handle().unwrap();
        let held = handle.lock().unwrap();

        let mover = {
            let (state, one) = (Arc::clone(&state), one.clone());
            std::thread::spawn(move || set_head_to(&state, &one))
        };
        let marker = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || add_marker(&state, 2.0, "n".into()))
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!mover.is_finished() && !marker.is_finished());
        assert!(state.dispatcher.try_lock().is_ok());
        assert!(state.store.try_lock().is_ok());
        drop(held);
        assert!(mover.join().unwrap().is_ok());
        assert!(marker.join().unwrap().is_ok());
    }

    #[test]
    fn a_relative_path_is_refused() {
        let state = Workspace::new();
        assert!(matches!(
            open(&state, Path::new("relative/dir")),
            Err(CommandError::InvalidPath(_))
        ));
    }

    // -----------------------------------------------------------------------
    // Renders (stage 4)
    // -----------------------------------------------------------------------

    /// The `selection_frames` conversion `render_range` runs.
    mod selection_frames_tests {
        use super::super::selection_frames;

        #[test]
        fn converts_seconds_at_the_session_rate() {
            let r = selection_frames(1.0, 2.5, 44_100);
            assert_eq!(r.start_frame, 44_100);
            assert_eq!(r.end_frame, 110_250);
        }

        /// The rate comes from the session node, not a constant. Exporting
        /// a 48 kHz session with 44.1 kHz frame maths would cut the
        /// selection ~8% short.
        #[test]
        fn follows_the_sessions_own_sample_rate() {
            let r = selection_frames(1.0, 2.0, 48_000);
            assert_eq!(r.start_frame, 48_000);
            assert_eq!(r.end_frame, 96_000);
        }

        /// Sub-frame positions truncate rather than round, so the exported
        /// region never starts before what the user selected.
        #[test]
        fn truncates_toward_the_start_of_the_selection() {
            let r = selection_frames(0.999_999, 1.000_001, 44_100);
            assert_eq!(r.start_frame, 44_099);
            assert_eq!(r.end_frame, 44_100);
        }

        /// Nothing between the timeline and here validates the range. A
        /// negative second must saturate to frame 0 rather than wrap to a
        /// huge positive, which would hand `render_to_wav` a start past the
        /// end of the audio.
        #[test]
        fn a_negative_position_saturates_to_zero() {
            let r = selection_frames(-3.0, 1.0, 44_100);
            assert_eq!(r.start_frame, 0);
            assert_eq!(r.end_frame, 44_100);
        }
    }

    /// Each failure of `tools::render::node` reads as the command it came
    /// through worded it before the render moved into that module.
    #[test]
    fn a_failed_render_reads_as_it_did_before_the_module() {
        use tools::render::Error;
        assert_eq!(
            render_error(Error::Node(session::Error::NodeNotFound("abc".into()))),
            "session error: node not found: abc"
        );
        assert_eq!(
            render_error(Error::Render(audio_engine::Error::InvalidRange)),
            "audio engine error: render range end is before start"
        );
        assert_eq!(
            render_error(Error::Cache {
                dir: "previews".into(),
                source: std::io::Error::other("disk full"),
            }),
            "io error: disk full"
        );
        assert_eq!(render_error(Error::Refused("no".into())), "no");
        assert_eq!(
            render_error(Error::Poisoned("store")),
            CommandError::Poisoned("store").to_string()
        );
    }

    /// The clip sources of the head, and that each is in `dir`'s store.
    fn head_sources_in_store(state: &Workspace, dir: &Path) -> Vec<PathBuf> {
        let handle = state.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let head = store.head().unwrap();
        let paths: Vec<PathBuf> = store
            .get(head)
            .unwrap()
            .state
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.source_path.clone()))
            .collect();
        for p in &paths {
            assert!(
                session::audio_store::in_store(dir, p),
                "{p:?} is not in {dir:?}'s store"
            );
        }
        tools::rederive::materialize(&store, head).expect("the copy's audio is rebuilt by name");
        assert!(paths.iter().all(|p| p.is_file()), "{paths:?}");
        paths
    }

    /// Clips of every node in `dir`'s store that name a file outside its
    /// store, as the web open counts them before it refuses a project.
    fn outside_clips(dir: &Path, nodes: &[SessionNode]) -> usize {
        nodes
            .iter()
            .flat_map(|n| &n.state.tracks)
            .flat_map(|t| &t.clips)
            .filter(|c| !session::audio_store::in_store(dir, &c.source_path))
            .count()
    }

    /// Writes a node naming `outside` as track 0's clip and makes it the
    /// head: a node saved before #1367, or a restored store.
    fn name_in_head(state: &Workspace, outside: &Path) {
        let handle = state.store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let head = store.head().unwrap();
        let mut node = store.get(head).unwrap();
        node.state.tracks[0].clips[0].source_path = outside.to_path_buf();
        let id = store.append(node).unwrap();
        store.set_head(id).unwrap();
    }

    /// On a server, opening a project whose node names another project's
    /// file copies nothing in and reads nothing there: the clip is this
    /// project's file of that name, which it does not have, so playing it is
    /// refused rather than reading the other file.
    #[test]
    fn a_server_open_copies_in_no_file_of_another_project() {
        tools::with_project_limits(|| {
            let (tmp, dir, state) = opened("p");
            let src = tmp.path().join("upload.wav");
            write_wav(&src);
            load_files_named(&state, &[src.to_string_lossy().into_owned()], None).unwrap();
            let theirs = tmp.path().join("bob/p/b/.audiograph/derived");
            std::fs::create_dir_all(&theirs).unwrap();
            let secret = theirs.join("bobsecret.wav");
            write_wav(&secret);
            name_in_head(&state, &secret);
            drop(state);

            let state = Arc::new(Workspace::new());
            let mut outside = usize::MAX;
            open_project_with(&state, dir.clone(), |_, nodes| {
                outside = outside_clips(&dir, nodes);
            })
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            let here = session::audio_store::derived_dir(&dir).join("bobsecret.wav");
            assert!(!here.exists(), "the other project's file was copied in");
            assert_eq!(outside, 0, "the clip reads this project's file of the name");
            let played = run_track_tool(&state, "measure", serde_json::json!({"track": 0}));
            assert!(
                played.is_err(),
                "played the other project's audio: {played:?}"
            );
            assert!(!here.exists());
        });
    }

    /// A node naming a file elsewhere (not a project's store) is left as
    /// written for the web open to refuse, and nothing is copied.
    #[test]
    fn a_server_open_leaves_a_file_elsewhere_for_the_open_to_refuse() {
        tools::with_project_limits(|| {
            let (tmp, dir, state) = opened("p");
            let src = tmp.path().join("upload.wav");
            write_wav(&src);
            load_files_named(&state, &[src.to_string_lossy().into_owned()], None).unwrap();
            let elsewhere = tmp.path().join("bob/take.wav");
            std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
            write_wav(&elsewhere);
            name_in_head(&state, &elsewhere);
            drop(state);
            let before = wavs_under(&dir).len();

            let state = Arc::new(Workspace::new());
            let mut outside = 0;
            open_project_with(&state, dir.clone(), |_, nodes| {
                outside = outside_clips(&dir, nodes);
            })
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            assert_eq!(outside, 1, "the web open refuses this project");
            assert_eq!(wavs_under(&dir).len(), before, "nothing was copied in");
        });
    }

    /// A server Save As copy whose own audio was all swept opens with no
    /// clip outside its store (so the web open lets it through) and plays.
    #[test]
    fn a_swept_server_copy_opens_and_plays() {
        tools::with_project_limits(|| {
            let (tmp, _dir, state) = opened("p");
            let src = tmp.path().join("upload.wav");
            write_wav(&src);
            load_files_named(&state, &[src.to_string_lossy().into_owned()], None).unwrap();
            run_track_tool(
                &state,
                "silence_region",
                serde_json::json!({"track": 0, "start_sec": 0.1, "end_sec": 0.2}),
            )
            .expect("an edit");
            let dest = tmp.path().join("copy");
            save_as(&state, dest.clone()).unwrap();
            drop(state);
            for f in wavs_under(&dest.join(".audiograph")) {
                std::fs::remove_file(f).unwrap();
            }

            let state = Arc::new(Workspace::new());
            let mut outside = usize::MAX;
            open_project_with(&state, dest.clone(), |_, nodes| {
                outside = outside_clips(&dest, nodes);
            })
            .unwrap();
            assert_eq!(outside, 0, "the web open would refuse the copy");
            head_sources_in_store(&state, &dest);
            run_track_tool(&state, "measure", serde_json::json!({"track": 0}))
                .expect("the copy plays");
        });
    }

    fn wavs_under(dir: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(wavs_under(&p));
            } else if p.extension().is_some_and(|x| x == "wav") {
                out.push(p);
            }
        }
        out
    }

    /// On a server, a Save As copy whose own audio a sweep removed before its
    /// first edit reads the original's files after a restart; its next edit
    /// is saved naming the copy's own files of those names (#1367), which a
    /// rebuild then puts back, and the original's are left alone.
    #[test]
    fn a_server_copy_whose_audio_was_swept_still_edits() {
        tools::with_project_limits(|| {
            let (tmp, _dir, state) = opened("p");
            let src = tmp.path().join("upload.wav");
            write_wav(&src);
            let out =
                load_files_named(&state, &[src.to_string_lossy().into_owned()], None).unwrap();
            assert_eq!(out.tracks_loaded, 1, "{out:?}");
            let dest = tmp.path().join("copy");
            save_as(&state, dest.clone()).unwrap();
            let swept = wavs_under(&dest.join(".audiograph"));
            assert!(!swept.is_empty());
            for f in &swept {
                std::fs::remove_file(f).unwrap();
            }
            // A fresh workspace on the copy, as after a server restart.
            let state = Arc::new(Workspace::new());
            open(&state, &dest).unwrap();
            run_track_tool(
                &state,
                "set_track_gain",
                serde_json::json!({"track": 0, "db": -3.0}),
            )
            .expect("the edit is saved");
            head_sources_in_store(&state, &dest);
        });
    }

    /// The same for an undo in a copy to a node whose file was swept there.
    #[test]
    fn a_server_copy_undone_to_a_swept_node_still_edits() {
        tools::with_project_limits(|| {
            let (tmp, _dir, state) = opened("p");
            let src = tmp.path().join("upload.wav");
            write_wav(&src);
            load_files_named(&state, &[src.to_string_lossy().into_owned()], None).unwrap();
            let loaded = head_of(&state).unwrap();
            run_track_tool(
                &state,
                "silence_region",
                serde_json::json!({"track": 0, "start_sec": 0.1, "end_sec": 0.2}),
            )
            .expect("an edit");
            let load_file = {
                let handle = state.store_handle().unwrap();
                let store = handle.lock().unwrap();
                store.get(loaded).unwrap().state.tracks[0].clips[0]
                    .source_path
                    .file_name()
                    .unwrap()
                    .to_owned()
            };
            let dest = tmp.path().join("copy");
            save_as(&state, dest.clone()).unwrap();
            // The sweep takes the copy's file only the older node names.
            let swept = session::audio_store::derived_dir(&dest).join(&load_file);
            std::fs::remove_file(&swept).unwrap();
            let state = Arc::new(Workspace::new());
            open(&state, &dest).unwrap();
            set_head_to(&state, &loaded.to_hex()).expect("undo");
            run_track_tool(
                &state,
                "set_track_gain",
                serde_json::json!({"track": 0, "db": -3.0}),
            )
            .expect("the edit is saved");
            let paths = head_sources_in_store(&state, &dest);
            assert!(paths.contains(&swept), "{paths:?}");
        });
    }

    /// A one-second mono WAV that is not silence (a sawtooth), written by hand
    /// so the test needs no audio dependency. A render of it at another gain
    /// differs from it, so a write onto it shows.
    fn write_wav(path: &Path) {
        let frames = 8_000u32;
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&8_000u32.to_le_bytes());
        b.extend_from_slice(&16_000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            b.extend_from_slice(&(((i % 100) as i16 - 50) * 200).to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    /// A project that loaded `original` in place and took 6 dB off it, opened
    /// the way the app opens one. Returns the folder, the state, the node
    /// before the gain and the head.
    fn project_playing(original: &Path) -> (tempfile::TempDir, Arc<Workspace>, String, String) {
        let dir = tempdir().unwrap();
        {
            let mut store = Store::open(dir.path()).unwrap();
            let mut clipboard = None;
            let dispatcher = tools::ToolDispatcher::default_dispatcher();
            for (tool, args) in [
                ("load", serde_json::json!({ "path": original })),
                ("gain", serde_json::json!({ "track": 0, "db": -6.0 })),
            ] {
                let mut ctx = tools::ToolContext {
                    store: &mut store,
                    user_message: "",
                    clipboard: &mut clipboard,
                    allowed_tools: None,
                };
                match dispatcher.invoke(tool, args, &mut ctx).expect("invoke") {
                    tools::ToolResult::Ok(_) => {}
                    tools::ToolResult::Error(m) => panic!("{tool} failed: {m}"),
                }
            }
        }
        let state = Arc::new(Workspace::new());
        open(&state, dir.path()).unwrap();
        let head = head_hex(&state).unwrap();
        let before = node(&state, &head).unwrap().parent.unwrap().to_hex();
        (dir, state, before, head)
    }

    fn a_wav(root: &Path) -> PathBuf {
        let wav = root.join("take.wav");
        write_wav(&wav);
        wav
    }

    const WAIT: std::time::Duration = std::time::Duration::from_millis(150);

    /// "Export Selection" writes to a path the user picks in a save dialog,
    /// and the dialog will happily offer the recording the session plays from
    /// (#653).
    #[test]
    fn export_selection_will_not_write_over_the_recording_the_session_plays() {
        let music = tempdir().unwrap();
        let original = a_wav(music.path());
        let before = std::fs::read(&original).unwrap();
        let (_dir, state, _, head) = project_playing(&original);

        let answer = render_range(
            &state,
            head,
            0.0,
            0.5,
            original.to_string_lossy().into_owned(),
        );

        let now = std::fs::read(&original).unwrap();
        assert!(
            now == before,
            "the recording was written over (it was {} bytes, it is {} now)",
            before.len(),
            now.len()
        );
        let message = answer.expect_err("a refused export is an error the window shows");
        assert!(
            message.contains("take.wav") && message.contains("another"),
            "{message}"
        );
    }

    #[test]
    fn export_selection_still_writes_a_new_file_and_over_an_earlier_export() {
        let music = tempdir().unwrap();
        let original = a_wav(music.path());
        let before = std::fs::read(&original).unwrap();
        let (_dir, state, _, head) = project_playing(&original);
        let out = music.path().join("selection.wav");

        for _ in 0..2 {
            let answer = render_range(
                &state,
                head.clone(),
                0.0,
                0.5,
                out.to_string_lossy().into_owned(),
            )
            .expect("an export to a path nobody reads");
            assert!(answer["frames_written"].as_u64().unwrap() > 0, "{answer}");
            assert_eq!(answer["warnings"], serde_json::json!([]));
        }
        assert_eq!(std::fs::read(&original).unwrap(), before);
    }

    /// A meter with `left` seconds of render time, counting the renders it
    /// let start (#1215, #1376).
    struct Budget {
        left: std::sync::Mutex<f64>,
        renders: std::sync::Mutex<usize>,
    }

    impl Budget {
        fn left(&self) -> f64 {
            *self.left.lock().unwrap()
        }
        fn renders(&self) -> usize {
            *self.renders.lock().unwrap()
        }
    }

    impl audio_engine::meter::RenderMeter for Budget {
        fn check(&self) -> Result<(), String> {
            if self.left() <= 0.0 {
                return Err("render limit reached for today".into());
            }
            *self.renders.lock().unwrap() += 1;
            Ok(())
        }
        fn left(&self) -> Option<f64> {
            Some(Budget::left(self).max(0.0))
        }
        fn record(&self, secs: f64) {
            *self.left.lock().unwrap() -= secs;
        }
        fn stopped(&self, _left: f64) -> String {
            "render limit reached for today: stopped partway".into()
        }
    }

    fn metered(state: &Workspace, secs: f64) -> Arc<Budget> {
        let budget = Arc::new(Budget {
            left: std::sync::Mutex::new(secs),
            renders: std::sync::Mutex::new(0),
        });
        state.set_render_meter(budget.clone());
        budget
    }

    fn in_scope<R>(state: &Workspace, f: impl FnOnce() -> R) -> R {
        let meter = state.render_meter();
        audio_engine::meter::scoped(meter.as_ref(), f)
    }

    /// Compare renders a whole side each, and each is charged the time it
    /// took; with no render time left, it is refused with the meter's
    /// sentence and charged nothing (#1215, #1376).
    #[test]
    fn compare_renders_are_counted_and_refused_with_no_time_left() {
        let music = tempdir().unwrap();
        let (_dir, state, before, head) = project_playing(&a_wav(music.path()));
        let budget = metered(&state, 0.0);
        let err =
            in_scope(&state, || prepare_compare(&state, &before, &head)).expect_err("no time left");
        assert!(err.contains("render limit reached"), "{err}");
        assert_eq!(budget.renders(), 0, "nothing charged");

        let (_dir2, state2, before2, head2) = project_playing(&a_wav(music.path()));
        let budget2 = metered(&state2, 10.0);
        in_scope(&state2, || prepare_compare(&state2, &before2, &head2)).expect("in budget");
        assert_eq!(budget2.renders(), 2, "both sides charged");
        assert!(
            budget2.left() < 10.0 && budget2.left() > 9.0,
            "{}",
            budget2.left()
        );
    }

    /// A render the agent's tool makes is counted through the workspace's
    /// dispatcher, with no scope of the caller's (#1215).
    #[test]
    fn an_agent_render_is_counted_and_refused_with_no_time_left() {
        let music = tempdir().unwrap();
        let (_dir, state, _, head) = project_playing(&a_wav(music.path()));
        let budget = metered(&state, 0.0);
        let store = state.store_handle().unwrap();
        let run = |node: &str| {
            let mut store = store.lock().unwrap();
            let mut clipboard = None;
            let mut ctx = tools::ToolContext {
                store: &mut store,
                user_message: "",
                clipboard: &mut clipboard,
                allowed_tools: None,
            };
            state.dispatcher.lock().unwrap().invoke(
                "render_preview",
                serde_json::json!({ "node_id": node }),
                &mut ctx,
            )
        };
        let refused = format!("{:?}", run(&head));
        assert!(refused.contains("render limit reached"), "{refused}");
        assert_eq!(budget.renders(), 0, "nothing charged");

        *budget.left.lock().unwrap() = 5.0;
        match run(&head).expect("in budget") {
            tools::ToolResult::Ok(_) => {}
            tools::ToolResult::Error(m) => panic!("{m}"),
        }
        assert_eq!(budget.renders(), 1, "one render charged");
        assert!(budget.left() < 5.0, "{}", budget.left());
    }

    /// The window's selection export is counted the same way.
    #[test]
    fn a_selection_export_is_counted() {
        let music = tempdir().unwrap();
        let (_dir, state, _, head) = project_playing(&a_wav(music.path()));
        let budget = metered(&state, 5.0);
        let out = music.path().join("sel.wav");
        in_scope(&state, || {
            render_range(
                &state,
                head.clone(),
                0.0,
                1e6,
                out.to_string_lossy().into_owned(),
            )
        })
        .expect("in budget");
        assert_eq!(budget.renders(), 1);
        assert!(
            budget.left() < 5.0 && budget.left() > 4.0,
            "{}",
            budget.left()
        );
    }

    #[test]
    fn the_renders_refuse_with_no_project_and_a_bad_or_missing_node() {
        let state = Workspace::new();
        let bad = "not-hex";
        let none = "00".repeat(32);
        let no_session = CommandError::NoSession.to_string();
        assert_eq!(render_preview(&state, &none).unwrap_err(), no_session);
        assert_eq!(
            prepare_compare(&state, &none, &none).unwrap_err(),
            no_session
        );
        assert_eq!(
            render_range(&state, none.clone(), 0.0, 1.0, "x.wav".into()).unwrap_err(),
            no_session
        );

        let music = tempdir().unwrap();
        let (_dir, state, _, head) = project_playing(&a_wav(music.path()));
        assert_eq!(
            render_preview(&state, bad).unwrap_err(),
            CommandError::InvalidNodeId(bad.into()).to_string()
        );
        assert!(render_preview(&state, &none).is_err());
        // A node that is not there leaves the open compare as it was.
        assert!(prepare_compare(&state, &head, &none).is_err());
        assert_eq!(state.compare.lock().unwrap().open_id(), None);
        assert!(!state.window_mix.lock().unwrap().is_held());
    }

    /// `render_preview` answers the cached file and the window holds it; the
    /// next one takes the hold over, and a failed one leaves it.
    #[test]
    fn a_preview_is_cached_and_the_window_holds_the_latest() {
        let music = tempdir().unwrap();
        let (_dir, state, before, head) = project_playing(&a_wav(music.path()));

        let first = render_preview(&state, &head).unwrap();
        assert!(Path::new(&first).is_file(), "{first}");
        assert!(state.window_mix.lock().unwrap().is_held());
        // The same node again is the same entry.
        assert_eq!(render_preview(&state, &head).unwrap(), first);
        // Another node: another entry, and the hold moves to it.
        let second = render_preview(&state, &before).unwrap();
        assert_ne!(second, first);
        assert!(Path::new(&second).is_file());
        assert!(state.window_mix.lock().unwrap().is_held());
        // A render that fails changes nothing the window shows.
        assert!(render_preview(&state, &"00".repeat(32)).is_err());
        assert!(state.window_mix.lock().unwrap().is_held());
    }

    /// A compare renders both sides, holds them until it ends, a newer compare
    /// ends the older, and ending a stale one changes nothing.
    #[test]
    fn a_compare_holds_both_sides_until_it_ends_and_a_newer_one_ends_the_older() {
        let music = tempdir().unwrap();
        let (_dir, state, before, head) = project_playing(&a_wav(music.path()));

        let one = prepare_compare(&state, &before, &head).unwrap();
        let first = one["compare_id"].as_u64().unwrap();
        for side in ["a_path", "b_path"] {
            assert!(Path::new(one[side].as_str().unwrap()).is_file(), "{one}");
        }
        assert_eq!(one["a_warnings"], serde_json::json!([]));
        assert_eq!(state.compare.lock().unwrap().open_id(), Some(first));

        let two = prepare_compare(&state, &head, &before).unwrap();
        let second = two["compare_id"].as_u64().unwrap();
        assert_ne!(first, second);
        assert_eq!(state.compare.lock().unwrap().open_id(), Some(second));

        // The bar of the first closes as the second opens: nothing changes.
        end_compare(&state, first).unwrap();
        assert_eq!(state.compare.lock().unwrap().open_id(), Some(second));
        end_compare(&state, second).unwrap();
        assert_eq!(state.compare.lock().unwrap().open_id(), None);
    }

    /// A render waits for the store's lock and for nothing else before it has
    /// it. The store's lock is let go before the render permit is taken, so with
    /// the permit held elsewhere the render waits on it with the store free;
    /// and the window's mix is taken alone, last, with neither held.
    #[test]
    fn a_render_takes_the_store_and_the_permit_apart_and_the_window_mix_alone() {
        let music = tempdir().unwrap();
        let (_dir, state, before, head) = project_playing(&a_wav(music.path()));
        let handle = state.store_handle().unwrap();
        let preview = |state: &Arc<Workspace>, node: &str| {
            let (state, node) = (Arc::clone(state), node.to_owned());
            std::thread::spawn(move || render_preview(&state, &node))
        };

        // A tool holds the store: the render waits, and holds nothing else.
        let held = handle.lock().unwrap();
        let waiting = preview(&state, &head);
        std::thread::sleep(WAIT);
        assert!(
            !waiting.is_finished(),
            "the render did not wait for the store"
        );
        assert!(state.dispatcher.try_lock().is_ok());
        assert!(state.store.try_lock().is_ok());
        assert!(state.project_dir.try_lock().is_ok());
        assert!(state.window_mix.try_lock().is_ok());
        assert!(state.compare.try_lock().is_ok());
        drop(held);
        waiting.join().unwrap().unwrap();

        // The permit is held (the node before the head, not rendered yet, so
        // a render is needed): the render waits on it with the store let go.
        let permit = tools::render::RenderPermit::acquire();
        let waiting = preview(&state, &before);
        std::thread::sleep(WAIT);
        assert!(
            !waiting.is_finished(),
            "the render did not wait for a render permit"
        );
        assert!(handle.try_lock().is_ok(), "the render held the store");
        assert!(state.dispatcher.try_lock().is_ok());
        assert!(state.store.try_lock().is_ok());
        assert!(state.window_mix.try_lock().is_ok());
        drop(permit);
        waiting.join().unwrap().unwrap();

        // The window's mix is held by someone: the render has finished with
        // the store and its permit and waits on the mix alone.
        let mix = state.window_mix.lock().unwrap();
        let waiting = preview(&state, &head);
        std::thread::sleep(WAIT);
        assert!(
            !waiting.is_finished(),
            "the render did not wait for the mix"
        );
        assert!(handle.try_lock().is_ok(), "the render held the store");
        assert!(state.dispatcher.try_lock().is_ok());
        drop(mix);
        waiting.join().unwrap().unwrap();
    }

    /// A compare takes the compare's lock alone, with the store let go;
    /// an export waits on the store as a preview does and takes no slot.
    #[test]
    fn a_compare_and_an_export_take_no_slot_and_the_compare_lock_alone() {
        let music = tempdir().unwrap();
        let (_dir, state, before, head) = project_playing(&a_wav(music.path()));
        let handle = state.store_handle().unwrap();

        let compare = state.compare.lock().unwrap();
        let waiting = {
            let (state, a, b) = (Arc::clone(&state), before.clone(), head.clone());
            std::thread::spawn(move || prepare_compare(&state, &a, &b))
        };
        std::thread::sleep(WAIT);
        assert!(
            !waiting.is_finished(),
            "the compare did not wait for its lock"
        );
        assert!(handle.try_lock().is_ok(), "the compare held the store");
        assert!(state.store.try_lock().is_ok());
        assert!(state.window_mix.try_lock().is_ok());
        drop(compare);
        waiting.join().unwrap().unwrap();

        let out = music.path().join("sel.wav");
        let held = handle.lock().unwrap();
        let export = {
            let (state, head) = (Arc::clone(&state), head.clone());
            let out = out.to_string_lossy().into_owned();
            std::thread::spawn(move || render_range(&state, head, 0.0, 0.5, out))
        };
        std::thread::sleep(WAIT);
        assert!(
            !export.is_finished(),
            "the export did not wait for the store"
        );
        assert!(state.store.try_lock().is_ok());
        assert!(state.window_mix.try_lock().is_ok());
        assert!(state.compare.try_lock().is_ok());
        drop(held);
        export.join().unwrap().unwrap();
    }
}
