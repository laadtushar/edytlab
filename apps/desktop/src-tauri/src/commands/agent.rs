//! The agent: a chat turn, the plan gate and what the window tells a running turn.

use tauri::{AppHandle, Runtime, State};
use tools::Range;

use app_core::commands::agent::{self, EditedStep};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// The chat turn and the plan gate
// ---------------------------------------------------------------------------
//
// The bodies are in `app_core::commands::agent` (ADR 0013, §9 row 1); each
// command here hands the workspace and a host to its body, and keeps the
// async-ness it had: `send_message` and `set_plan_first` await across their
// work and put each lock wait on the blocking pool themselves (#498), and the
// two that stay synchronous take no lock a tool holds.

/// Run one chat turn; its events go to the window as they happen. See
/// [`app_core::commands::agent::send_message`].
#[tauri::command]
pub async fn send_message<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    text: String,
    disabled_tools: Vec<String>,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::send_message(state, &host, text, disabled_tools).await?)
}

/// Turn "plan before acting" on or off, and save it. See
/// [`app_core::commands::agent::set_plan_first`].
#[tauri::command]
pub async fn set_plan_first<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    enabled: bool,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::set_plan_first(state, &host, enabled).await?)
}

/// Whether Plan first is on. See [`app_core::commands::agent::get_plan_first`].
#[tauri::command]
pub async fn get_plan_first<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<bool> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::get_plan_first(state, &host)?)
}

/// Decline the plan on the card. See [`app_core::commands::agent::reject_plan`].
#[tauri::command]
pub async fn reject_plan<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::reject_plan(state, &host)?)
}

/// The card's Run button, with any edited steps. See
/// [`app_core::commands::agent::approve_plan`].
#[tauri::command]
pub async fn approve_plan<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    steps: Option<Vec<EditedStep>>,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::approve_plan(state, &host, steps)?)
}

/// The timeline's selection, for the next turn's context. See
/// [`app_core::commands::agent::set_selection_context`].
#[tauri::command]
pub fn set_selection_context<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    range: Option<Range>,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::set_selection_context(state, &host, range)?)
}

/// Stop the running chat turn at its next wait; answers whether one was
/// running. See [`app_core::commands::agent::stop_chat_turn`].
#[tauri::command]
pub fn stop_chat_turn<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<bool> {
    let host = TauriHost::new(app);
    Ok(agent::stop_chat_turn(state.inner(), &host)?)
}

/// Ask a running long tool to stop at its next checkpoint. See
/// [`app_core::commands::agent::cancel_long_running_tool`].
#[tauri::command]
pub fn cancel_long_running_tool<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent::cancel_long_running_tool(state, &host)?)
}
