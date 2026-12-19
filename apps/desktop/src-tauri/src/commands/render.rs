//! Rendering a node for the transport, the A/B compare and the export selection.

use tauri::{AppHandle, Runtime, State};

use crate::state::AppState;

use super::*;

// ---------------------------------------------------------------------------
// render_preview
// ---------------------------------------------------------------------------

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
/// holding anything and never touch this slot (`AppState::window_mix`).
#[tauri::command]
pub async fn render_preview(state: State<'_, AppState>, node: String) -> CmdResult<String> {
    blocking(&state, move |state| {
        crate::open_project::render_preview(state, &node)
    })
    .await
}

// ---------------------------------------------------------------------------
// get_render_warnings
// ---------------------------------------------------------------------------

/// Where in the session a stored effect sits, as the window names it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenderWarningScope {
    /// A track's own chain: its index in the session (what the tools'
    /// `track` argument takes) and its name.
    Track { index: usize, name: String },
    /// A bus's chain.
    Bus { name: String },
    /// The master bus.
    Master,
}

/// Why the render leaves a stored effect out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderWarningReason {
    /// The effect exists, but this build cannot run it in a chain yet.
    NotYetStreamable,
    /// No effect of that kind exists.
    Unknown,
}

/// One switched-on effect in a stored chain that the render leaves out
/// (#520, #532).
///
/// The same finding as `audio_engine::effect_chain::SkippedEffect`, the one
/// the agent's render tools report, in a shape the window phrases for
/// itself: it names the place, the kind and the reason, and leaves the
/// sentence to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RenderWarning {
    pub scope: RenderWarningScope,
    /// Position in the stored chain, bypassed entries counted: the index
    /// `remove_effect` and `set_effect_bypassed` take.
    pub effect_index: usize,
    pub kind: String,
    pub reason: RenderWarningReason,
}

/// What a render leaves out (`tools::render::LeftOutEffect`), as the window
/// phrases it.
pub(crate) fn render_warnings(left_out: &[tools::render::LeftOutEffect]) -> Vec<RenderWarning> {
    use audio_engine::effect_chain::{ChainScope, KindSupport};
    left_out
        .iter()
        .cloned()
        .map(|skipped| RenderWarning {
            scope: match skipped.scope {
                ChainScope::Track { index, name } => RenderWarningScope::Track { index, name },
                ChainScope::Bus { name } => RenderWarningScope::Bus { name },
                ChainScope::Master => RenderWarningScope::Master,
            },
            effect_index: skipped.index,
            kind: skipped.kind,
            reason: match skipped.support {
                KindSupport::Unknown => RenderWarningReason::Unknown,
                // `Streamable` is never skipped; the engine's own sentence
                // folds everything else into "cannot run it yet" too.
                _ => RenderWarningReason::NotYetStreamable,
            },
        })
        .collect()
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
#[tauri::command]
pub async fn get_render_warnings(
    state: State<'_, AppState>,
    node: String,
) -> CmdResult<Vec<RenderWarning>> {
    blocking(&state, move |state| {
        let session_node = crate::open_project::node(state, &node)?;
        Ok(render_warnings(&tools::render::left_out(
            &session_node.state,
        )))
    })
    .await
}

// ---------------------------------------------------------------------------
// prepare_compare
// ---------------------------------------------------------------------------

/// Pre-render both A and B nodes so the frontend A/B toggle is gapless.
///
/// Each side is the project's preview cache entry for its node,
/// `<project>/.audiograph/previews/<node>.wav`: the same file
/// `render_preview` makes for that node, rendered only if it is not there
/// already (#575). Nothing is written anywhere else, and a cache that cannot
/// be written is an error. The asset scope already covers the cache, since
/// `allow_assets_in_dir` grants it with the project.
///
/// The bar loads a side from its file on every switch, so both entries are
/// held out of the cache's eviction, from before they are looked up until
/// `end_compare` (or the next compare) lets them go. Held entries are
/// outside the cache's cap, so a long session whose two sides do not fit in
/// the cap together (an hour-long mix) can still be compared, and a preview
/// rendered while the bar is open evicts only other entries. The cache is
/// over its cap by at most the pair, and back under it once the pair is let
/// go. A side bigger than the cap on its own is an error, as it is for
/// `render_preview`. Starting a compare ends the one before: the window has
/// one bar.
///
/// Returns `{ "a_path": "…", "b_path": "…", "a_warnings": […],
/// "b_warnings": […], "compare_id": n }` — the caller feeds the paths to
/// the audio engine on each A/B button click so the switch is instant (no
/// render latency on toggle), and hands `compare_id` to `end_compare` when
/// the bar closes. The warnings are what each side's render leaves out
/// (`get_render_warnings`' list for that node), so a comparison can say that
/// one side is missing an effect it stores (#532).
#[tauri::command]
pub async fn prepare_compare(
    a: String,
    b: String,
    state: State<'_, AppState>,
) -> CmdResult<serde_json::Value> {
    blocking(&state, move |state| {
        crate::open_project::prepare_compare(state, &a, &b)
    })
    .await
}

// ---------------------------------------------------------------------------
// end_compare
// ---------------------------------------------------------------------------

/// The A/B bar for compare `compare_id` has closed: its two renders are
/// ordinary preview-cache entries again (#575). They count against the cap
/// once more, and the cache is evicted back under it now, least recently
/// used first, which is usually the pair.
///
/// Ending a compare that is not the open one, because a newer one has
/// started since, changes nothing, so a bar that closes as another opens
/// cannot let go of the other's renders.
#[tauri::command]
pub async fn end_compare(state: State<'_, AppState>, compare_id: u64) -> CmdResult<()> {
    // Letting a pair go evicts files: on the blocking pool.
    blocking(&state, move |state| {
        crate::open_project::end_compare(state, compare_id)
    })
    .await
}

// ---------------------------------------------------------------------------
// accept_b
// ---------------------------------------------------------------------------

/// Accept the B side of an A/B compare: set the session head to `b`.
///
/// Returns the new head hex so the frontend can update its local head
/// pointer without a separate `get_session_head` round-trip.
#[tauri::command]
pub async fn accept_b<R: Runtime>(
    b: String,
    _app: AppHandle<R>,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        Ok(crate::open_project::accept_head(state, &b)?)
    })
    .await
}

// ---------------------------------------------------------------------------
// render_range
// ---------------------------------------------------------------------------

/// Export a user-defined selection (start_sec … end_sec) of the session node
/// identified by `node_id` to `out_path` as a 16-bit PCM WAV.
///
/// The frontend calls this when the user clicks "Export Selection" in the
/// chat header. Frame conversion is done here (seconds × sample_rate) so the
/// frontend never has to know the session's sample rate.
///
/// The answer carries `warnings`: the stored effects the file was written
/// without, the same list `get_render_warnings` gives for the node.
#[tauri::command]
pub async fn render_range(
    state: State<'_, AppState>,
    node_id: String,
    start_sec: f64,
    end_sec: f64,
    out_path: String,
) -> CmdResult<serde_json::Value> {
    blocking(&state, move |state| {
        crate::open_project::render_range(state, node_id, start_sec, end_sec, out_path)
    })
    .await
}
