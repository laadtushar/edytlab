//! The user's memory files, and agent profiles: list, read, write and delete
//! the profile files, and which one the agent runs on.
//!
//! The agent-profile commands are shims over their bodies in
//! [`app_core::commands::agent_profiles`], where their documentation is.

use tauri::{AppHandle, Runtime, State};

use app_core::commands::agent_profiles;

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

// memory: the bodies are in `app_core::commands::memory` (ADR 0013, §9 row 1)

pub use app_core::commands::agent_profiles::{
    AgentProfileContent, AgentProfileModel, AgentProfileSummary,
};
// ---------------------------------------------------------------------------

/// The memory file for `scope` (`"global"` or `"project"`). File work, so on
/// the blocking pool. See [`app_core::commands::memory::read_memory`].
#[tauri::command]
pub async fn read_memory<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    scope: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(app_core::commands::memory::read_memory(
            state, &host, scope,
        )?)
    })
    .await
}

/// Replace the memory file for `scope`. See
/// [`app_core::commands::memory::write_memory`].
#[tauri::command]
pub async fn write_memory<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    scope: String,
    contents: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(app_core::commands::memory::write_memory(
            state, &host, scope, contents,
        )?)
    })
    .await
}

// ---------------------------------------------------------------------------
// agent profiles: list / read / upsert / delete + active selection
// ---------------------------------------------------------------------------

/// The saved profiles. See [`agent_profiles::list_agent_profiles`].
#[tauri::command]
pub async fn list_agent_profiles<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Vec<AgentProfileSummary>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(agent_profiles::list_agent_profiles(state, &host)?)
    })
    .await
}

/// One profile. See [`agent_profiles::read_agent_profile`].
#[tauri::command]
pub async fn read_agent_profile<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
) -> CmdResult<AgentProfileContent> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(agent_profiles::read_agent_profile(state, &host, name)?)
    })
    .await
}

/// Save a profile. See [`agent_profiles::upsert_agent_profile`].
#[tauri::command]
pub async fn upsert_agent_profile<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
    content: AgentProfileContent,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent_profiles::upsert_agent_profile(state, &host, name, content).await?)
}

/// Delete a profile. See [`agent_profiles::delete_agent_profile`].
#[tauri::command]
pub async fn delete_agent_profile<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent_profiles::delete_agent_profile(state, &host, name).await?)
}

/// The active profile's name. See [`agent_profiles::get_active_agent_profile`].
#[tauri::command]
pub async fn get_active_agent_profile<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Option<String>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(agent_profiles::get_active_agent_profile(state, &host)?)
    })
    .await
}

/// Choose the profile the agent runs on. See [`agent_profiles::set_active_agent_profile`].
#[tauri::command]
pub async fn set_active_agent_profile<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: Option<String>,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(agent_profiles::set_active_agent_profile(state, &host, name).await?)
}
