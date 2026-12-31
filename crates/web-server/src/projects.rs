//! Projects as ids (ADR 0013 §2, §4, §7; #1187).
//!
//! On the web a project is an id the user owns, not a folder they pick: its
//! folder is `<root>/u/<user>/p/<id>/`, and its display name is in its
//! `project.json`. An id is 32 lowercase hex digits ([`new_id`]); anything
//! else is refused before it is joined to a path, so a request can name only
//! a folder directly under the user's own `p/`, never the user's top folder,
//! its `cfg/` (settings and saved keys), another user's folder or anything
//! outside the data root.
//!
//! These commands run here, in [`server_command`], before the shared command
//! registry, which is compared name for name with the desktop's handlers:
//!
//! | command | arguments | answer |
//! |---|---|---|
//! | `create_project` | `{name}` | `{path: id, name}`, an empty project |
//! | `list_recent_projects` | none | the user's projects, newest first, as the desktop's recents rows with the id as `path` |
//! | `delete_project` | `{id}` | `null`; closes it first if it is open and idle (409 while it works) |
//! | `open_project` | `{path: id}` | the desktop's `ProjectInfo`, with the id as `path` |
//! | `save_project_as` | `{dest: id}` | the desktop's `CopyReport`; `dest` is a project `create_project` just made, still empty |
//! | `forget_recent_project` | any | 501: on the web the list is the user's projects, so a row goes by deleting it |
//!
//! `open_project` and `save_project_as` run the app-core bodies the desktop
//! runs (`open_project_with`, `save_as`) on the folder the id names.

use std::path::{Path, PathBuf};

use app_core::project::{read_meta, write_meta, ProjectMeta, RecentProject};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::admission::DISK_FULL;
use crate::cmd::{error_body, refusal_answer};
use crate::quota::OVER_QUOTA;
use crate::registry::{DataRoot, Refusal, Replace, WorkspaceRegistry};
use crate::AppState;

/// The folder under a user's own that holds their projects.
pub const PROJECTS_DIR: &str = "p";

/// The request header naming the project a tab has open (§2). A command sent
/// from a tab whose project is no longer the workspace's open one is refused
/// ([`check_tab_project`]).
pub const PROJECT_HEADER: &str = "x-edytlab-project";

/// The longest display name `create_project` takes, in characters: the
/// rule every track, bus and project name follows (`tools::names`).
pub const MAX_NAME_CHARS: usize = tools::names::MAX_NAME_CHARS;

/// What a tab hears when it sends a command for a project its workspace no
/// longer has open (another tab opened a different one, or it was evicted).
pub const STALE_TAB: &str =
    "This tab's project is no longer the open one; reload the page to carry on.";

/// Why a project command was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectError {
    /// Not an id this server hands out (400).
    #[error("not a project id")]
    BadId,
    /// No such project for this user (404).
    #[error("no such project")]
    NotFound,
    /// The name is empty, too long or holds control characters (400).
    #[error("a project name must be 1 to {MAX_NAME_CHARS} characters, with no control characters")]
    BadName,
    /// `save_project_as` was pointed at a project that already holds work (409).
    #[error("save a copy into a new, empty project")]
    NotEmpty,
    /// This server has no data root, so there is nowhere to keep projects (501).
    #[error("this server keeps no projects (start it with --data-root)")]
    NoDataRoot,
    /// The disk refused (500). The text is for the log, not the page.
    #[error("could not change the project folder")]
    Io(String),
    /// A copy that would not fit in the user's storage (507).
    #[error("{OVER_QUOTA}")]
    OverQuota,
}

impl ProjectError {
    /// The status the page gets.
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadId | Self::BadName => StatusCode::BAD_REQUEST,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::NotEmpty => StatusCode::CONFLICT,
            Self::NoDataRoot => StatusCode::NOT_IMPLEMENTED,
            Self::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::OverQuota => StatusCode::INSUFFICIENT_STORAGE,
        }
    }
}

/// A fresh project id: 32 lowercase hex digits.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Whether `s` has the shape of an id [`new_id`] hands out. Nothing else is
/// ever joined to a path.
pub fn is_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The folder of `user`'s project `id`, whether or not it exists.
///
/// The second check cannot fail for an id [`is_id`] accepts; it is here so a
/// later change to the id rule cannot make a project of the user's top
/// folder or their `cfg/` (security review, 2026-12-21).
pub fn folder(data: &DataRoot, user: &str, id: &str) -> Result<PathBuf, ProjectError> {
    if !is_id(id) {
        return Err(ProjectError::BadId);
    }
    let dir = data.projects_dir(user).join(id);
    if !is_project_folder(data, user, &dir) {
        return Err(ProjectError::BadId);
    }
    Ok(dir)
}

/// Whether `dir` may be one of `user`'s projects: directly under their
/// `p/`, and so never their top folder, their `cfg/` or anything else.
pub fn is_project_folder(data: &DataRoot, user: &str, dir: &Path) -> bool {
    dir.parent() == Some(data.projects_dir(user).as_path())
        && dir != data.user_dir(user)
        && dir != data.config_dir(user)
        && dir.file_name().and_then(|n| n.to_str()).is_some_and(is_id)
}

/// The id of the project open in `dir`, if `dir` is one of `user`'s.
pub fn id_of(data: &DataRoot, user: &str, dir: &Path) -> Option<String> {
    if !is_project_folder(data, user, dir) {
        return None;
    }
    dir.file_name()?.to_str().map(str::to_owned)
}

/// The folder of an existing project.
fn existing(data: &DataRoot, user: &str, id: &str) -> Result<PathBuf, ProjectError> {
    let dir = folder(data, user, id)?;
    // Not `is_dir`, which follows a link: a planted `p/<id>` link to another
    // user's project must not open as this user's (security review).
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        Ok(dir)
    } else {
        Err(ProjectError::NotFound)
    }
}

fn clean_name(name: &str) -> Result<String, ProjectError> {
    tools::names::checked_name("the project name", name).map_err(|_| ProjectError::BadName)
}

fn now() -> String {
    // As `open_project_with` stamps `last_opened_at`.
    chrono::Utc::now().to_rfc3339()
}

/// Makes an empty project named `name` for `user` and returns its row.
pub fn create(data: &DataRoot, user: &str, name: &str) -> Result<RecentProject, ProjectError> {
    let name = clean_name(name)?;
    let id = new_id();
    let dir = folder(data, user, &id)?;
    // Private to the server, as every folder under a user's is (§7.4).
    crate::registry::make_private_dir(&dir).map_err(|e| ProjectError::Io(e.to_string()))?;
    let created = now();
    let meta = ProjectMeta {
        name: name.clone(),
        created_at: Some(created),
        ..ProjectMeta::from_dir(&dir)
    };
    if let Err(e) = write_meta(&dir, &meta) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(ProjectError::Io(e.to_string()));
    }
    Ok(RecentProject {
        path: id,
        name,
        last_opened_at: None,
        missing: false,
    })
}

/// `user`'s projects, most recently opened (or made) first.
pub fn list(data: &DataRoot, user: &str) -> Vec<RecentProject> {
    let Ok(entries) = std::fs::read_dir(data.projects_dir(user)) else {
        return Vec::new();
    };
    let mut rows: Vec<(String, RecentProject)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let id = e.file_name().to_str().filter(|n| is_id(n))?.to_owned();
            let meta = read_meta(&e.path());
            let sort = meta
                .last_opened_at
                .clone()
                .or_else(|| meta.created_at.clone())
                .unwrap_or_default();
            Some((
                sort,
                RecentProject {
                    path: id,
                    name: meta.name,
                    last_opened_at: meta.last_opened_at,
                    // Listed from the folders that are there.
                    missing: false,
                },
            ))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Deletes `user`'s project `id`, closing it first if it is open and idle.
pub fn delete(
    registry: &WorkspaceRegistry,
    downloads: &crate::archive::Downloads,
    data: &DataRoot,
    user: &str,
    id: &str,
) -> Result<Result<(), ProjectError>, crate::registry::Refusal> {
    let dir = match existing(data, user, id) {
        Ok(dir) => dir,
        Err(e) => return Ok(Err(e)),
    };
    // Never beside an open or a Save As of the user's: one that had not yet
    // made its workspace live would write the folder back (#1380).
    let _hold = registry.hold_projects(user);
    registry.close_project(user, &dir)?;
    // A download holds no lease, so nothing above waits for it: once the
    // delete is admitted, a download of this project is stopped before its
    // folder goes. One of another project goes on (#1389, #1396).
    downloads.stop_project(user, &dir);
    Ok(std::fs::remove_dir_all(&dir).map_err(|e| ProjectError::Io(e.to_string())))
}

/// Makes every folder in the project `dir` private to the server
/// ([`crate::registry::make_private_dir`]): the store and the app-core
/// writers make theirs with the process umask, so an open or a Save As
/// tightens what they made. Links are not followed. A failure is logged:
/// the folder above is private already, so nothing else can reach in.
pub fn tighten(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        if let Err(e) = crate::registry::make_private_dir(&folder) {
            tracing::warn!(folder = %folder.display(), error = %e, "could not make a project folder private");
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        stack.extend(
            entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path()),
        );
    }
}

/// Whether `dir` holds nothing but the `project.json` [`create`] wrote.
fn is_fresh(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries
        .filter_map(Result::ok)
        .all(|e| e.file_name() == app_core::project::PROJECT_FILE)
}

/// The clips of `nodes` that name a file outside `dir`'s three store
/// folders (`.audiograph/derived/`, `.audiograph/clipboard/`, `generated/`).
///
/// On the web no clip may name anything else (ADR 0013 §4 point 1): a
/// replay rebuilds audio from the paths a node records, so a project that
/// names another user's file would read it. Uploads are imported into
/// `derived/` and Save As rebinds into the copy's own folders, so a project
/// made here has none; the open refuses one that does, as a backstop to the
/// tool-path guard.
pub fn foreign_clips(dir: &Path, nodes: &[session::SessionNode]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = nodes
        .iter()
        .flat_map(|n| n.state.tracks.iter())
        .flat_map(|t| t.clips.iter())
        .map(|c| c.source_path.clone())
        .filter(|p| !session::audio_store::in_store(dir, p))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Why an open failed.
enum OpenFailed {
    Command(app_core::error::CommandError),
    Foreign(usize),
    /// The folder was deleted before the open got to it: opening would
    /// make it again, empty (#1380).
    Gone,
}

/// Refuses a command sent from a tab whose project is not the one its
/// workspace has open: the header names one id, the workspace has another
/// (or none). A request without the header (a tab that has not opened a
/// project yet) is let through, so a new tab can boot beside an open one.
pub fn check_tab_project(
    data: Option<&DataRoot>,
    user: &str,
    headers: &HeaderMap,
    open: Option<&Path>,
) -> Result<(), &'static str> {
    match headers.get(PROJECT_HEADER) {
        None => Ok(()),
        Some(sent) => check_tab_id(data, user, sent.to_str().ok(), open),
    }
}

/// As [`check_tab_project`], for a tab that sends its project's id another
/// way (`?project=` on a link it opens): `sent` is that id, `None` if it is
/// not text.
pub fn check_tab_id(
    data: Option<&DataRoot>,
    user: &str,
    sent: Option<&str>,
    open: Option<&Path>,
) -> Result<(), &'static str> {
    let open_id = match (data, open) {
        (Some(data), Some(dir)) => id_of(data, user, dir),
        // Without a data root (local dev) a project is a folder path.
        (None, Some(dir)) => dir.to_str().map(str::to_owned),
        (_, None) => None,
    };
    match (sent, open_id) {
        (Some(sent), Some(open)) if sent == open => Ok(()),
        _ => Err(STALE_TAB),
    }
}

/// The commands this module answers, by name.
pub const SERVER_COMMANDS: &[&str] = &[
    "create_project",
    "list_recent_projects",
    "delete_project",
    "open_project",
    "save_project_as",
    "forget_recent_project",
];

fn refused(status: StatusCode, text: &str) -> Response {
    error_body(status, text).into_response()
}

fn project_refused(err: &ProjectError) -> Response {
    if let ProjectError::Io(detail) = err {
        tracing::error!(error = %detail, "a project command failed on the disk");
    }
    refused(err.status(), &err.to_string())
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, Response> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| {
        refused(
            StatusCode::BAD_REQUEST,
            &format!("invalid arguments: missing field `{key}`"),
        )
    })
}

/// Answers `name` if it is one of [`SERVER_COMMANDS`], or `None` so the
/// caller goes on to the shared registry.
///
/// Without a data root (local development, the e2e suite) `open_project`,
/// `save_project_as` and the recents go on to the registry, where the web's
/// policy refuses them (501, `policy::OFF`: they take a path on the server),
/// and the id commands answer here, with 501.
pub async fn server_command(
    state: &AppState,
    user: &str,
    name: &str,
    args: &Value,
) -> Option<Response> {
    if !SERVER_COMMANDS.contains(&name) {
        return None;
    }
    let data = state.registry.data().cloned();
    if data.is_none() && !matches!(name, "create_project" | "delete_project") {
        return None;
    }
    let slot = match state.limits.admit(user, crate::limits::Ask::Light) {
        Ok(slot) => slot,
        // Every refusal is worded in one place, Retry-After included.
        Err(limited) => return Some(crate::cmd::limited_answer(state, user, limited)),
    };
    // Every command passes the registry's door, as the shared ones do, so a
    // user it refuses (waitlisted, deleted, no room) is refused here too.
    // The lease goes at once: `open` needs the workspace idle.
    if let Err(r) = state.registry.lease(user) {
        drop(slot);
        return Some(refusal_answer(&r));
    }
    let answer = match data {
        None => project_refused(&ProjectError::NoDataRoot),
        Some(data) => run(state, &data, user, name, args).await,
    };
    drop(slot);
    Some(answer)
}

async fn run(state: &AppState, data: &DataRoot, user: &str, name: &str, args: &Value) -> Response {
    match name {
        "forget_recent_project" => refused(
            StatusCode::NOT_IMPLEMENTED,
            "on the web the list is your projects; delete a project to remove it",
        ),
        "list_recent_projects" => Json(list(data, user)).into_response(),
        "create_project" => create_command(state, data, user, args).await,
        "delete_project" => delete_command(state, data, user, args).await,
        "open_project" => open_command(state, data, user, args).await,
        "save_project_as" => save_as_command(state, data, user, args).await,
        other => unreachable!("SERVER_COMMANDS names a command with no body: {other}"),
    }
}

/// Runs disk work off the async workers, as the registry's command bodies
/// are.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work)
        .await
        .expect("a project command's disk work panicked")
}

async fn create_command(state: &AppState, data: &DataRoot, user: &str, args: &Value) -> Response {
    // Past the server's disk high-water mark nothing new is written (#1194):
    // a new project, or a copy that may be gigabytes.
    if !state.registry.admission().disk_ok() {
        return refused(StatusCode::INSUFFICIENT_STORAGE, DISK_FULL);
    }
    let name = match string_arg(args, "name") {
        Ok(name) => name.to_owned(),
        Err(res) => return res,
    };
    // Charged to the user's quota like any other write: over it, nothing new.
    let lease = match state.registry.lease(user) {
        Ok(lease) => lease,
        Err(r) => return refusal_answer(&r),
    };
    if lease.quota().is_over() {
        return refused(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA);
    }
    let (data, user) = (data.clone(), user.to_owned());
    // The lease goes into the disk work, so a client that disconnects lets
    // the workspace idle only once the project is written (#1250).
    let created = blocking(move || {
        let row = create(&data, &user, &name);
        if row.is_ok() {
            lease.quota().recount();
        }
        row
    })
    .await;
    match created {
        Ok(row) => Json(json!({ "path": row.path, "name": row.name })).into_response(),
        Err(e) => project_refused(&e),
    }
}

async fn delete_command(state: &AppState, data: &DataRoot, user: &str, args: &Value) -> Response {
    let id = match string_arg(args, "id") {
        Ok(id) => id.to_owned(),
        Err(res) => return res,
    };
    // Deleting the open project closes it, which needs it idle: a read the
    // page has in flight is waited for, briefly (#1336).
    if let Ok(dir) = existing(data, user, &id) {
        state
            .registry
            .settle(user, |e| e.project_dir().as_deref() == Some(dir.as_path()))
            .await;
    }
    let registry = state.registry.clone();
    let downloads = std::sync::Arc::clone(&state.downloads);
    let (data, owner) = (data.clone(), user.to_owned());
    let deleted = blocking(move || delete(&registry, &downloads, &data, &owner, &id)).await;
    match deleted {
        Err(r) => refusal_answer(&r),
        Ok(Err(e)) => project_refused(&e),
        Ok(Ok(())) => {
            // The freed bytes show at once, so a user over the quota can
            // carry on after deleting.
            if let Ok(lease) = state.registry.existing(user) {
                lease.quota().recount();
            }
            Json(Value::Null).into_response()
        }
    }
}

/// The desktop's answer with the server's folder swapped for the id: the
/// page addresses projects by id and has no use for the server's paths.
fn with_id(mut info: Value, id: &str) -> Value {
    if let Some(obj) = info.as_object_mut() {
        obj.insert("path".into(), Value::String(id.to_owned()));
    }
    info
}

async fn open_command(state: &AppState, data: &DataRoot, user: &str, args: &Value) -> Response {
    let id = match string_arg(args, "path") {
        Ok(id) => id.to_owned(),
        Err(res) => return res,
    };
    let dir = match existing(data, user, &id) {
        Ok(dir) => dir,
        Err(e) => return project_refused(&e),
    };
    // Opening another project replaces the workspace, which needs it idle: a
    // read or view save the page has in flight is waited for, briefly (#1336).
    state
        .registry
        .settle(user, |e| e.project_dir().as_deref() != Some(dir.as_path()))
        .await;
    let opened = open_dir(state, user, dir, Replace::AnyIdle).await;
    match opened {
        Err(r) => refusal_answer(&r),
        Ok(Err(OpenFailed::Foreign(n))) => refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("this project names {n} audio file(s) outside its own folder, so it cannot be opened here"),
        ),
        Ok(Err(OpenFailed::Gone)) => project_refused(&ProjectError::NotFound),
        Ok(Err(OpenFailed::Command(e))) => {
            tracing::error!(error = %e, "open_project failed");
            refused(StatusCode::INTERNAL_SERVER_ERROR, "could not open the project")
        }
        Ok(Ok(info)) => match serde_json::to_value(info) {
            Ok(v) => Json(with_id(v, &id)).into_response(),
            Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        },
    }
}

/// Opens `dir`, the user's own project folder, in their workspace: the
/// foreign-clip refusal, the orphan sweep and the permission tightening
/// every open makes. When it was already open, answers as an open would.
async fn open_dir(
    state: &AppState,
    user: &str,
    dir: PathBuf,
    replace: Replace,
) -> Result<Result<app_core::support::ProjectInfo, OpenFailed>, Refusal> {
    let registry = state.registry.clone();
    let owner = user.to_owned();
    blocking(move || {
        let mut fresh = None;
        let body = |ws: &app_core::state::Workspace| {
            // Under the user's projects hold (`open_replacing`), so a delete
            // either finished before this or starts after the open.
            if !dir.is_dir() {
                return Err(OpenFailed::Gone);
            }
            let mut foreign = Vec::new();
            let info =
                app_core::open_project::open_project_with(ws, dir.clone(), |store, nodes| {
                    foreign = foreign_clips(&dir, nodes);
                    if foreign.is_empty() {
                        app_core::support::sweep_orphaned_audio_listed(store, nodes);
                    }
                })
                .map_err(OpenFailed::Command)?;
            if !foreign.is_empty() {
                // The count only: a clip's path can hold a file name the
                // user chose, which stays out of the log (#1361).
                tracing::warn!(
                    project = %dir.display(),
                    clips = foreign.len(),
                    "refused a project whose clips name files outside its store"
                );
                return Err(OpenFailed::Foreign(foreign.len()));
            }
            tighten(&dir);
            // A key saved before the project opened (the first-run settings)
            // makes an agent only now that a project is open, as the
            // desktop's open does; without it every message answers "no
            // agent configured".
            app_core::agent_settings::reapply_soon(ws);
            fresh = Some(info);
            Ok(())
        };
        let leased = registry.open_replacing(&owner, &dir, replace, body)?;
        // `open` grants the folder's reads itself. When the project was
        // already open, answer as an open would have.
        Ok(leased.map(|lease| {
            fresh.unwrap_or_else(|| app_core::support::ProjectInfo {
                path: dir.to_string_lossy().into_owned(),
                head: app_core::open_project::head_hex(lease.workspace()).ok(),
            })
        }))
    })
    .await
}

/// A command from a tab whose workspace was evicted while it idled (15
/// minutes, or to make room) arrives at a fresh workspace with no project
/// open, and would be refused as from a stale tab. Opens the project the
/// tab names again first, so the person's next edit goes through: only
/// their own project, only while no project is open, so a project another
/// of their tabs opened meanwhile is never replaced. True when it opened.
pub async fn reopen_for_evicted_tab(state: &AppState, user: &str, headers: &HeaderMap) -> bool {
    let Some(data) = state.registry.data() else {
        return false;
    };
    let Some(id) = headers.get(PROJECT_HEADER).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Ok(dir) = existing(data, user, id) else {
        return false;
    };
    match open_dir(state, user, dir, Replace::OnlyEmpty).await {
        Ok(Ok(_)) => true,
        Ok(Err(OpenFailed::Command(e))) => {
            tracing::error!(error = %e, "reopening an evicted tab's project failed");
            false
        }
        Ok(Err(OpenFailed::Foreign(_) | OpenFailed::Gone)) | Err(_) => false,
    }
}

async fn save_as_command(state: &AppState, data: &DataRoot, user: &str, args: &Value) -> Response {
    // Past the server's disk high-water mark nothing new is written (#1194):
    // a new project, or a copy that may be gigabytes.
    if !state.registry.admission().disk_ok() {
        return refused(StatusCode::INSUFFICIENT_STORAGE, DISK_FULL);
    }
    let id = match string_arg(args, "dest") {
        Ok(id) => id.to_owned(),
        Err(res) => return res,
    };
    let dest = match existing(data, user, &id) {
        Ok(dir) => dir,
        Err(e) => return project_refused(&e),
    };
    if !is_fresh(&dest) {
        return project_refused(&ProjectError::NotEmpty);
    }
    // Save As moves this workspace to the copy in place, so it runs alone:
    // a request checked against the old project must not run on the new one.
    let lease = match state.registry.exclusive(user).await {
        Ok(lease) => lease,
        Err(r) => return refusal_answer(&r),
    };
    if lease.quota().is_over() {
        return refused(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA);
    }
    let host = std::sync::Arc::clone(lease.host());
    let registry = state.registry.clone();
    let owner = user.to_owned();
    let copied = blocking(move || {
        // Never beside a delete of the user's: a copy into a destination
        // deleted meanwhile would make it again (#1380).
        let _hold = registry.hold_projects(&owner);
        if !dest.is_dir() {
            return Err(ProjectError::NotFound);
        }
        if !is_fresh(&dest) {
            return Err(ProjectError::NotEmpty);
        }
        // The copy is as large as the project it copies, less its caches:
        // that room is held until the copy is counted, so a copy can't take the storage past
        // the limit (the check above only asks whether it is already over).
        let size = app_core::open_project::project_dir(lease.workspace())
            .map(|dir| app_core::project::copy_size_bound(&dir))
            .unwrap_or(0);
        let _room = lease
            .quota()
            .reserve(size)
            .map_err(|_| ProjectError::OverQuota)?;
        // The copy refuses a folder that is not empty, so the name
        // `create_project` wrote is set aside and put back on the copy.
        let name = Some(read_meta(&dest).name);
        let _ = std::fs::remove_file(app_core::project::meta_path(&dest));
        let report = app_core::open_project::save_as(lease.workspace(), dest.clone());
        if let Some(name) = name {
            let mut meta = read_meta(&dest);
            meta.name = name;
            if let Err(e) = write_meta(&dest, &meta) {
                tracing::warn!(error = %e, "could not name the copy");
            }
        }
        if report.is_ok() {
            tighten(&dest);
            app_core::host::grant_project_read(&*host, &dest);
            // The agent holds the store it was built with, so left alone it
            // would go on editing the project this one just left (#506), as
            // the desktop's Save As rebuilds it.
            app_core::agent_settings::reapply_soon(lease.workspace());
        }
        lease.quota().recount();
        Ok(report)
    })
    .await;
    let copied = match copied {
        Ok(copied) => copied,
        Err(e) => return project_refused(&e),
    };
    match copied {
        Ok(report) => match serde_json::to_value(report) {
            Ok(v) => Json(v).into_response(),
            Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        },
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_id_shapes_are_ids() {
        assert!(is_id(&new_id()));
        for bad in [
            "",
            "..",
            "cfg",
            "../cfg",
            "ABCDEF0123456789abcdef0123456789",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef/123456789abcdef",
            "0123456789abcdef\u{0}123456789abcdef",
        ] {
            assert!(!is_id(bad), "{bad:?} must not be an id");
        }
    }

    /// Security review: a project folder is never the user's top folder or
    /// their config folder, whatever is asked.
    #[test]
    fn a_project_is_never_the_users_own_folder_or_cfg() {
        let data = DataRoot::new("/data");
        let user = "dana";
        assert!(!is_project_folder(&data, user, &data.user_dir(user)));
        assert!(!is_project_folder(&data, user, &data.config_dir(user)));
        assert!(!is_project_folder(&data, user, &data.projects_dir(user)));
        assert!(!is_project_folder(
            &data,
            user,
            &data.projects_dir(user).join("..").join("cfg")
        ));
        for asked in ["", ".", "..", "cfg", "../cfg", "../../dana/cfg"] {
            assert_eq!(
                folder(&data, user, asked),
                Err(ProjectError::BadId),
                "{asked:?}"
            );
        }
        let id = new_id();
        assert_eq!(
            folder(&data, user, &id).unwrap(),
            PathBuf::from("/data/u/dana/p").join(&id)
        );
    }

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(clean_name("  Demo  ").unwrap(), "Demo");
        assert_eq!(clean_name("   "), Err(ProjectError::BadName));
        assert_eq!(clean_name("a\nb"), Err(ProjectError::BadName));
        assert_eq!(
            clean_name(&"x".repeat(MAX_NAME_CHARS + 1)),
            Err(ProjectError::BadName)
        );
        assert!(clean_name(&"é".repeat(MAX_NAME_CHARS)).is_ok());
    }

    #[test]
    fn a_tab_without_the_header_passes_and_a_stale_one_is_refused() {
        let data = DataRoot::new("/data");
        let id = new_id();
        let open = data.projects_dir("dana").join(&id);
        let mut headers = HeaderMap::new();
        assert!(check_tab_project(Some(&data), "dana", &headers, Some(&open)).is_ok());
        headers.insert(PROJECT_HEADER, id.parse().unwrap());
        assert!(check_tab_project(Some(&data), "dana", &headers, Some(&open)).is_ok());
        assert_eq!(
            check_tab_project(Some(&data), "dana", &headers, None),
            Err(STALE_TAB)
        );
        let other = data.projects_dir("dana").join(new_id());
        assert_eq!(
            check_tab_project(Some(&data), "dana", &headers, Some(&other)),
            Err(STALE_TAB)
        );
    }
}
