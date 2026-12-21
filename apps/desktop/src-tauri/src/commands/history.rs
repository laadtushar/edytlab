//! Reading the session graph and moving its head: `get_session_head`, `get_node`, `get_graph`, `set_head_to`, `rename_node`.

use serde::Serialize;
use session::SessionNode;
use tauri::State;

use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// get_session_head
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_session_head(state: State<'_, Workspace>) -> CmdResult<String> {
    blocking(&state, |state| Ok(crate::open_project::head_hex(state)?)).await
}

// ---------------------------------------------------------------------------
// get_node
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_node(state: State<'_, Workspace>, id: String) -> CmdResult<SessionNode> {
    blocking(&state, move |state| {
        Ok(crate::open_project::node(state, &id)?)
    })
    .await
}

// ---------------------------------------------------------------------------
// get_graph
// ---------------------------------------------------------------------------

/// One node entry in the [`GraphSummary`] returned by [`get_graph`].
///
/// Stripped down from the full [`SessionNode`] so the frontend graph
/// view doesn't pull a complete `SessionState` per node — for a
/// 200-node session we only need ids, parent links, and display
/// metadata. Field names are hand-aligned with the TypeScript
/// `GraphNode` interface in `apps/desktop/src/lib/tauri-bridge.ts`.
#[derive(Debug, Clone, Serialize)]
pub struct GraphNode {
    pub id: String,
    pub parent: Option<String>,
    pub label: Option<String>,
    /// Best-effort tool name. We don't store the producing tool
    /// explicitly on `SessionNode` today, so we derive it from the
    /// first whitespace-delimited token of `label` (e.g. `"load
    /// foo.wav"` -> `"load"`). When `label` is `None` this is `None`
    /// and the UI falls back to displaying just the id prefix.
    pub tool: Option<String>,
    pub created_at: String,
}

/// All nodes plus the current head, returned by [`get_graph`].
///
/// This is the shape consumed by the M25 `<GraphView />` component.
/// Field names are hand-aligned with the TypeScript `GraphSummary`
/// interface in `apps/desktop/src/lib/tauri-bridge.ts`.
#[derive(Debug, Clone, Serialize)]
pub struct GraphSummary {
    pub nodes: Vec<GraphNode>,
    pub head: Option<String>,
}

#[tauri::command]
pub async fn get_graph(state: State<'_, Workspace>) -> CmdResult<GraphSummary> {
    blocking(&state, |state| {
        let (nodes, head) = crate::open_project::head_nodes(state)?;

        let graph_nodes = nodes
            .into_iter()
            .map(|n| GraphNode {
                id: n.id.to_hex(),
                parent: n.parent.map(|p| p.to_hex()),
                tool: n.label.as_deref().and_then(first_token).map(str::to_owned),
                label: n.label,
                created_at: n.created_at.to_rfc3339(),
            })
            .collect();

        Ok(GraphSummary {
            nodes: graph_nodes,
            head,
        })
    })
    .await
}

/// First whitespace-delimited token of `s`, or `None` if `s` is blank.
fn first_token(s: &str) -> Option<&str> {
    s.split_whitespace().next()
}

/// Move the session head pointer to `node_id`. Used by undo and redo
/// and by the graph view's context menu ("Set as head"). Returns the new
/// head as hex on success.
///
/// Off the main thread (`async`): moving to a node whose audio was swept
/// replays the edits that made it, which can take seconds, and a sync
/// command would hold the window still for all of it. On the blocking pool
/// too (#498): the replay and the wait for the store lock both block, and
/// neither should hold one of the runtime's workers.
#[tauri::command]
pub async fn set_head_to(state: State<'_, Workspace>, node_id: String) -> CmdResult<String> {
    blocking(&state, move |state| {
        Ok(crate::open_project::set_head_to(state, &node_id)?)
    })
    .await
}

/// Set or clear a human-readable label on a node. Pass an empty
/// string to clear. Used by the graph view's "Rename" overlay.
// The store lock can be held by a running tool for its whole length, so
// the wait is on the blocking pool, off the main thread (#421) and off the
// runtime's workers (#498).
#[tauri::command]
pub async fn rename_node(
    state: State<'_, Workspace>,
    node_id: String,
    label: String,
) -> CmdResult<()> {
    blocking(&state, move |state| {
        Ok(crate::open_project::rename_node(state, &node_id, label)?)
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

    #[test]
    fn first_token_handles_typical_labels() {
        assert_eq!(super::first_token("load /tmp/foo.wav"), Some("load"));
        assert_eq!(super::first_token("normalize"), Some("normalize"));
        assert_eq!(super::first_token(""), None);
        assert_eq!(super::first_token("   "), None);
        assert_eq!(super::first_token("  trim  end"), Some("trim"));
    }
}
