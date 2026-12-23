//! Reading the session graph and moving its head: `get_session_head`,
//! `get_node`, `get_graph`, `set_head_to`, `rename_node`.

use serde::Serialize;
use session::SessionNode;

use crate::error::CommandError;
use crate::host::Host;
use crate::open_project;
use crate::state::Workspace;

/// The head of the open project's session, as hex.
pub fn get_session_head(ws: &Workspace, _host: &dyn Host) -> Result<String, CommandError> {
    open_project::head_hex(ws)
}

/// One node of the session, by its hex id.
pub fn get_node(ws: &Workspace, _host: &dyn Host, id: String) -> Result<SessionNode, CommandError> {
    open_project::node(ws, &id)
}

/// One node entry in the [`GraphSummary`] returned by [`get_graph`].
///
/// Stripped down from the full [`SessionNode`] so the frontend graph
/// view doesn't pull a complete `SessionState` per node: it needs only
/// ids, parent links and display metadata, which the store reads
/// without parsing any state ([`session::NodeHeader`], #1206). Field names are hand-aligned with the TypeScript
/// `GraphNode` interface in `apps/desktop/src/lib/tauri-bridge.ts`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GraphNode {
    /// The node's id, as hex.
    pub id: String,
    /// Its parent's id, as hex; `None` for the root.
    pub parent: Option<String>,
    /// The label the edit or the user gave it.
    pub label: Option<String>,
    /// Best-effort tool name. We don't store the producing tool
    /// explicitly on `SessionNode` today, so we derive it from the
    /// first whitespace-delimited token of `label` (e.g. `"load
    /// foo.wav"` -> `"load"`). When `label` is `None` this is `None`
    /// and the UI falls back to displaying just the id prefix.
    pub tool: Option<String>,
    /// When it was made, RFC 3339.
    pub created_at: String,
}

/// All nodes plus the current head, returned by [`get_graph`].
///
/// This is the shape consumed by the M25 `<GraphView />` component.
/// Field names are hand-aligned with the TypeScript `GraphSummary`
/// interface in `apps/desktop/src/lib/tauri-bridge.ts`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GraphSummary {
    /// Every node of the session.
    pub nodes: Vec<GraphNode>,
    /// The head's id, as hex; `None` before the first edit.
    pub head: Option<String>,
}

/// Every node of the session and its head, for the graph view.
pub fn get_graph(ws: &Workspace, _host: &dyn Host) -> Result<GraphSummary, CommandError> {
    let (nodes, head) = open_project::head_nodes(ws)?;
    let nodes = nodes
        .into_iter()
        .map(|n| GraphNode {
            id: n.id.to_hex(),
            parent: n.parent.map(|p| p.to_hex()),
            tool: n.label.as_deref().and_then(first_token).map(str::to_owned),
            label: n.label,
            created_at: n.created_at.to_rfc3339(),
        })
        .collect();
    Ok(GraphSummary { nodes, head })
}

/// First whitespace-delimited token of `s`, or `None` if `s` is blank.
fn first_token(s: &str) -> Option<&str> {
    s.split_whitespace().next()
}

/// Move the session head pointer to `node_id`. Used by undo and redo
/// and by the graph view's context menu ("Set as head"). Returns the new
/// head as hex on success.
///
/// Moving to a node whose audio was swept replays the edits that made it,
/// which can take seconds.
pub fn set_head_to(
    ws: &Workspace,
    _host: &dyn Host,
    node_id: String,
) -> Result<String, CommandError> {
    open_project::set_head_to(ws, &node_id)
}

/// Set or clear a human-readable label on a node. Pass an empty
/// string to clear. Used by the graph view's "Rename" overlay.
pub fn rename_node(
    ws: &Workspace,
    _host: &dyn Host,
    node_id: String,
    label: String,
) -> Result<(), CommandError> {
    open_project::rename_node(ws, &node_id, label)
}

#[cfg(test)]
mod tests {
    use super::first_token;

    #[test]
    fn first_token_handles_typical_labels() {
        assert_eq!(first_token("load /tmp/foo.wav"), Some("load"));
        assert_eq!(first_token("normalize"), Some("normalize"));
        assert_eq!(first_token(""), None);
        assert_eq!(first_token("   "), None);
        assert_eq!(first_token("  trim  end"), Some("trim"));
    }
}
