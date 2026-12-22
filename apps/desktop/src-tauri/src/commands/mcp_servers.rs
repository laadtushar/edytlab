//! The MCP servers the user has configured: `list_mcp_servers`,
//! `read_mcp_server`, `upsert_mcp_server`, `delete_mcp_server` and
//! `restart_mcp_server`.
//!
//! The bodies are in `app_core::commands::mcp_servers` (ADR 0013, §9 row 1);
//! each command here hands the workspace and a host to its body. Saving,
//! deleting and restarting take the dispatcher lock, which a running tool can
//! hold (#498), so every body runs on the blocking pool.

use app_core::commands::mcp_servers::{self, McpServerEntry, McpServerListEntry};
use tauri::{AppHandle, Runtime, State};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

pub use app_core::commands::mcp_servers::start_enabled_mcp_servers;
pub(super) use app_core::commands::mcp_servers::validate_mcp_id;

/// Every configured server with its status. See
/// [`mcp_servers::list_mcp_servers`].
#[tauri::command]
pub async fn list_mcp_servers<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Vec<McpServerListEntry>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(mcp_servers::list_mcp_servers(state, &host)?)
    })
    .await
}

/// The server `id`'s configuration. See [`mcp_servers::read_mcp_server`].
#[tauri::command]
pub async fn read_mcp_server<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    id: String,
) -> CmdResult<McpServerEntry> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(mcp_servers::read_mcp_server(state, &host, id)?)
    })
    .await
}

/// Save the server `id`. See [`mcp_servers::upsert_mcp_server`].
#[tauri::command]
pub async fn upsert_mcp_server<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    id: String,
    entry: McpServerEntry,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(mcp_servers::upsert_mcp_server(state, &host, id, entry)?)
    })
    .await
}

/// Delete the server `id`. See [`mcp_servers::delete_mcp_server`].
#[tauri::command]
pub async fn delete_mcp_server<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    id: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(mcp_servers::delete_mcp_server(state, &host, id)?)
    })
    .await
}

/// Restart the server `id`. See [`mcp_servers::restart_mcp_server`].
#[tauri::command]
pub async fn restart_mcp_server<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    id: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(mcp_servers::restart_mcp_server(state, &host, id)?)
    })
    .await
}
