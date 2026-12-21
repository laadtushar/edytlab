//! Rendering a node for the transport, the A/B compare and the export selection.
//!
//! The bodies are in [`app_core::commands::render`]; these are the window's
//! doors to them. Each waits on the store's lock, which a running tool can
//! hold for its whole length, so the wait is on the blocking pool, off the
//! main thread (#421) and off the runtime's workers (#498).

use app_core::commands::render;
use tauri::{AppHandle, Runtime, State};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

pub use app_core::support::{RenderWarning, RenderWarningReason, RenderWarningScope};

/// The window's render of `node`; see [`render::render_preview`].
#[tauri::command]
pub async fn render_preview<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    node: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(render::render_preview(state, &host, node)?)
    })
    .await
}

/// The effects a render of `node` leaves out; see [`render::get_render_warnings`].
#[tauri::command]
pub async fn get_render_warnings<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    node: String,
) -> CmdResult<Vec<RenderWarning>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(render::get_render_warnings(state, &host, node)?)
    })
    .await
}

/// Pre-render both sides of an A/B compare; see [`render::prepare_compare`].
#[tauri::command]
pub async fn prepare_compare<R: Runtime>(
    app: AppHandle<R>,
    a: String,
    b: String,
    state: State<'_, Workspace>,
) -> CmdResult<serde_json::Value> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(render::prepare_compare(state, &host, a, b)?)
    })
    .await
}

/// The A/B bar has closed; see [`render::end_compare`].
#[tauri::command]
pub async fn end_compare<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    compare_id: u64,
) -> CmdResult<()> {
    // Letting a pair go evicts files: on the blocking pool.
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(render::end_compare(state, &host, compare_id)?)
    })
    .await
}

/// Accept the B side of an A/B compare; see [`render::accept_b`].
#[tauri::command]
pub async fn accept_b<R: Runtime>(
    b: String,
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| Ok(render::accept_b(state, &host, b)?)).await
}

/// Export a selection of a node as a WAV; see [`render::render_range`].
#[tauri::command]
pub async fn render_range<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    node_id: String,
    start_sec: f64,
    end_sec: f64,
    out_path: String,
) -> CmdResult<serde_json::Value> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(render::render_range(
            state, &host, node_id, start_sec, end_sec, out_path,
        )?)
    })
    .await
}
