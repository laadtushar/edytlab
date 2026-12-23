//! Rendering a node for the transport, the A/B compare and the export selection.

use crate::error::CommandError;
use crate::host::Host;
use crate::open_project;
use crate::state::Workspace;
use crate::support::{render_warnings, RenderWarning};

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
pub fn render_preview(
    ws: &Workspace,
    _host: &dyn Host,
    node: String,
) -> Result<String, CommandError> {
    // A malformed id or one the project does not have is told apart from a
    // render that failed, as `get_render_warnings` does (#1362).
    open_project::node(ws, &node)?;
    open_project::render_preview(ws, &node).map_err(CommandError::RenderFailed)
}

/// The effects a render of `node` leaves out, so the window can say so.
///
/// A stored effect the renderer cannot run no longer fails a render (#531):
/// it is left out and reported. `render_preview` answers a bare path, and a
/// cached preview has no report at all, so the window asks for the warnings
/// by node instead, whenever the node it shows changes. A node id hashes the
/// state, so the answer for an id never changes; after the effect is
/// removed or bypassed the head is another node and the answer is empty.
///
/// Reads the node and nothing else: no render, no audio, no render permit.
pub fn get_render_warnings(
    ws: &Workspace,
    _host: &dyn Host,
    node: String,
) -> Result<Vec<RenderWarning>, CommandError> {
    let session_node = open_project::node(ws, &node)?;
    Ok(render_warnings(&tools::render::left_out(
        &session_node.state,
    )))
}

/// Pre-render both A and B nodes so the frontend A/B toggle is gapless.
///
/// Each side is the project's preview cache entry for its node,
/// `<project>/.audiograph/previews/<node>.r<generation>.wav`: the same file
/// `render_preview` makes for that node, rendered only if it is not there
/// already (#575). Nothing is written anywhere else, and a cache that cannot
/// be written is an error.
///
/// Both entries are held out of the cache's eviction, from before they are
/// looked up until `end_compare` (or the next compare) lets them go, so a
/// long session whose two sides do not fit in the cap together can still be
/// compared. Starting a compare ends the one before: the window has one bar.
///
/// Returns `{ "a_path": "…", "b_path": "…", "a_warnings": […],
/// "b_warnings": […], "compare_id": n }`. The warnings are what each side's
/// render leaves out (#532).
pub fn prepare_compare(
    ws: &Workspace,
    _host: &dyn Host,
    a: String,
    b: String,
) -> Result<serde_json::Value, CommandError> {
    open_project::prepare_compare(ws, &a, &b).map_err(CommandError::RenderFailed)
}

/// The A/B bar for compare `compare_id` has closed: its two renders are
/// ordinary preview-cache entries again (#575), and the cache is evicted
/// back under its cap now, least recently used first.
///
/// Ending a compare that is not the open one, because a newer one has
/// started since, changes nothing, so a bar that closes as another opens
/// cannot let go of the other's renders.
pub fn end_compare(ws: &Workspace, _host: &dyn Host, compare_id: u64) -> Result<(), CommandError> {
    open_project::end_compare(ws, compare_id).map_err(CommandError::RenderFailed)
}

/// Accept the B side of an A/B compare: set the session head to `b`.
///
/// Returns the new head hex so the frontend can update its local head
/// pointer without a separate `get_session_head` round-trip.
pub fn accept_b(ws: &Workspace, _host: &dyn Host, b: String) -> Result<String, CommandError> {
    open_project::accept_head(ws, &b)
}

/// Export a user-defined selection (start_sec … end_sec) of the session node
/// identified by `node_id` to `out_path` as a 16-bit PCM WAV.
///
/// Frame conversion is done here (seconds × sample_rate) so the frontend
/// never has to know the session's sample rate. The answer carries
/// `warnings`: the stored effects the file was written without, the same
/// list `get_render_warnings` gives for the node.
pub fn render_range(
    ws: &Workspace,
    _host: &dyn Host,
    node_id: String,
    start_sec: f64,
    end_sec: f64,
    out_path: String,
) -> Result<serde_json::Value, CommandError> {
    open_project::render_range(ws, node_id, start_sec, end_sec, out_path)
        .map_err(CommandError::RenderFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::CollectingHost;
    use crate::registry::{call, CallError};
    use serde_json::json;
    use std::sync::Arc;

    /// Every render command answers through the registry with the arguments
    /// Tauri sends, and with no project open each fails with the desktop's
    /// own error rather than an argument error.
    #[tokio::test]
    async fn the_registry_reaches_the_render_bodies_as_tauri_does() {
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let ws = Workspace::new();
        let node = "00".repeat(32);
        for (name, args) in [
            ("render_preview", json!({ "node": node })),
            ("get_render_warnings", json!({ "node": node })),
            ("prepare_compare", json!({ "a": node, "b": node })),
            ("accept_b", json!({ "b": node })),
            (
                "render_range",
                json!({ "nodeId": node, "startSec": 0.0, "endSec": 1.0, "outPath": "/tmp/x.wav" }),
            ),
        ] {
            let err = call(name, ws.clone(), Arc::clone(&host), args)
                .await
                .unwrap_err();
            assert!(
                matches!(err, CallError::Failed(_)),
                "{name}: the body's own error, not {err:?}"
            );
        }
        // Ending a compare that never started changes nothing.
        call("end_compare", ws, host, json!({ "compareId": 7 }))
            .await
            .expect("end_compare");
    }
}
