//! Reading the session graph and moving its head: `get_session_head`, `get_node`, `get_graph`, `set_head_to`, `rename_node`.
//!
//! The bodies are in `app_core::commands::history` (ADR 0013, §9 row 1); each
//! command here hands the workspace and a host to its body. Each waits on the
//! store lock, which a running tool can hold for its whole length, so the wait
//! is on the blocking pool, off the main thread (#421) and off the runtime's
//! workers (#498).

use app_core::commands::history::{self, GraphSummary};
use session::SessionNode;
use tauri::{AppHandle, Runtime, State};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

/// The head of the session, as hex. See [`history::get_session_head`].
#[tauri::command]
pub async fn get_session_head<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(history::get_session_head(state, &host)?)
    })
    .await
}

/// One node of the session. See [`history::get_node`].
#[tauri::command]
pub async fn get_node<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    id: String,
) -> CmdResult<SessionNode> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(history::get_node(state, &host, id)?)
    })
    .await
}

/// Every node and the head, for the graph view. See [`history::get_graph`].
#[tauri::command]
pub async fn get_graph<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<GraphSummary> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| Ok(history::get_graph(state, &host)?)).await
}

/// Move the head to `node_id` (undo, redo, "Set as head"); the new head. Off
/// the main thread too because moving to a node whose audio was swept replays
/// the edits that made it, which can take seconds. See
/// [`history::set_head_to`].
#[tauri::command]
pub async fn set_head_to<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    node_id: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(history::set_head_to(state, &host, node_id)?)
    })
    .await
}

/// Set or clear a node's label (the graph view's "Rename"). See
/// [`history::rename_node`].
#[tauri::command]
pub async fn rename_node<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    node_id: String,
    label: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(history::rename_node(state, &host, node_id, label)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::test_support::empty_session_state;
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn get_node_round_trips_an_appended_node() {
        let tmp = tempdir().unwrap();
        let state = Workspace::new();
        open_project_for_test(&state, tmp.path()).unwrap();

        let store_handle = state.store_handle().expect("store");
        let id = {
            let mut store = store_handle.lock().unwrap();
            store
                .append(session::SessionNode {
                    id: session::NodeId([0u8; 32]),
                    parent: None,
                    created_at: chrono::Utc::now(),
                    label: Some("test".into()),
                    reasoning: None,
                    state: empty_session_state(),
                    op: None,
                })
                .unwrap()
        };

        // Look the node up via the helper used by the command body.
        let node = {
            let store = store_handle.lock().unwrap();
            store.get(id).unwrap()
        };
        assert_eq!(node.id, id);
    }
}
