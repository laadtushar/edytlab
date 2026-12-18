//! Resources: the project as text a person can attach in the host (ADR 0010,
//! "Reads: tools for the model, resources for the person").
//!
//! Read-only, in every mode, and nothing a model needs that a tool does not
//! also give it. The three lists are the lines [`tools::session_lines`]
//! writes, the ones `list_session` pages, here in one piece (a person
//! attaches the list; a model's context is why the tool is paged). The
//! history is the node list with the head marked.

use rmcp::model::{Resource, ResourceContents};
use session::{NodeId, SessionNode, Store};
use tools::session_lines::{
    bus_line, marker_line, markers_by_time, session_rate, track_line, BusBrief, TrackBrief,
};

pub const TRACKS: &str = "edytlab://project/tracks";
pub const BUSES: &str = "edytlab://project/buses";
pub const MARKERS: &str = "edytlab://project/markers";
pub const HISTORY: &str = "edytlab://project/history";

/// The resources served, in listing order.
pub fn list() -> Vec<Resource> {
    [
        (
            TRACKS,
            "tracks",
            "Tracks",
            "One line per track: index, name, clips, gain, pan, effects.",
        ),
        (
            BUSES,
            "buses",
            "Buses",
            "One line per effects bus: name, id, sends, effects.",
        ),
        (
            MARKERS,
            "markers",
            "Markers",
            "One line per marker or region, in time order.",
        ),
        (
            HISTORY,
            "history",
            "History",
            "Every session node, oldest first, with its parent; the head is marked.",
        ),
    ]
    .into_iter()
    .map(|(uri, name, title, description)| {
        Resource::new(uri, name)
            .with_title(title)
            .with_description(description)
            .with_mime_type("text/plain")
    })
    .collect()
}

/// The text of `uri`, or `None` for a URI that is not one of the four.
/// `Err` is a store that could not be read.
pub fn read(store: &Store, uri: &str) -> Option<Result<ResourceContents, String>> {
    let text = match uri {
        TRACKS | BUSES | MARKERS => lines(store, uri),
        HISTORY => history(store),
        _ => return None,
    };
    Some(text.map(|t| ResourceContents::text(t, uri).with_mime_type("text/plain")))
}

fn lines(store: &Store, uri: &str) -> Result<String, String> {
    // A project with no node yet has nothing in it: an empty list, not an
    // error (`list_session` says "no session loaded" because a tool call
    // needs one; a resource is a listing).
    if store.head().is_none() {
        return Ok(String::new());
    }
    let state = tools::head_state(store)?;
    let lines: Vec<String> = match uri {
        TRACKS => {
            let rate = session_rate(&state);
            state
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| track_line(i, &TrackBrief::of(t, rate)))
                .collect()
        }
        BUSES => state
            .bus_routing
            .buses
            .iter()
            .map(|b| bus_line(&BusBrief::of(&state, b)))
            .collect(),
        _ => markers_by_time(&state.annotations)
            .into_iter()
            .map(marker_line)
            .collect(),
    };
    Ok(lines.concat())
}

/// `- <id> <time> "<label>"; parent <id>|none (head)` (a line each, as the
/// session lines are), oldest first. The id
/// is the whole hex id: it is what `fork_node`, `revert_to` and
/// `compare_nodes` take.
fn history(store: &Store) -> Result<String, String> {
    let mut nodes = store
        .list_nodes()
        .map_err(|e| format!("failed to list nodes: {e}"))?;
    nodes.sort_by(|a, b| (a.created_at, a.id.to_hex()).cmp(&(b.created_at, b.id.to_hex())));
    let head = store.head();
    Ok(nodes
        .iter()
        .map(|n| history_line(n, head))
        .collect::<String>())
}

fn history_line(node: &SessionNode, head: Option<NodeId>) -> String {
    let label = node
        .label
        .as_deref()
        .map(|l| l.replace(|c: char| c.is_control(), " "))
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "(no label)".to_string());
    let parent = node
        .parent
        .map_or_else(|| "none".to_string(), NodeId::to_hex);
    let mark = if head == Some(node.id) { " (head)" } else { "" };
    format!(
        "- {} {} \"{label}\"; parent {parent}{mark}\n",
        node.id.to_hex(),
        node.created_at.format("%Y-%m-%dT%H:%M:%SZ"),
    )
}
