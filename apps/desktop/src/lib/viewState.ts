/**
 * Turning view state into something to apply, and back (#156).
 *
 * `view.json` records where the user was: head, zoom, selection,
 * playhead. Reading it back is not quite a straight assignment, and the
 * awkward parts are worth keeping out of `App.tsx` where they would be
 * three conditionals inside an effect:
 *
 * * **Every field is optional and each is independently missing.** A
 *   project saved by an older build has a head and no zoom; one that
 *   was never played has no playhead. Applying `undefined` as a value
 *   would reset the very things it failed to restore.
 * * **The head is saved and never applied.** It is written 500 ms after
 *   the view settles, so it is the store's `HEAD` or older, and obeying
 *   it moves `HEAD` back on disk (#507). The store knows its own head:
 *   at launch the backend restored it, and `open_project` returns it. So
 *   `viewToApply` does not offer the head at all, and no caller can
 *   apply it by accident.
 * * **Nonsense is ignored rather than propagated.** A negative zoom or
 *   an inverted selection reads as a corrupt file, and the honest
 *   response is to leave that part of the view alone.
 */

import type { Selection } from "../components/Timeline";
import type { ViewState } from "./tauri-bridge";

/** What a caller should actually do, with only the parts worth doing. */
export interface ViewToApply {
  zoomPxPerSec?: number;
  selection?: Selection | null;
  playheadSec?: number;
}

/** Upper bound mirrors the timeline's own zoom ceiling. */
const MAX_ZOOM_PX_PER_SEC = 2000;

/**
 * Filter a stored view down to the parts that are present and sane.
 *
 * Returns an object whose absent keys mean "leave this alone", which is
 * the distinction that matters: `{}` is a valid result and means the
 * file had nothing usable in it.
 */
export function viewToApply(view: ViewState | null | undefined): ViewToApply {
  const out: ViewToApply = {};
  if (!view) return out;

  const zoom = view.zoom_px_per_sec;
  if (typeof zoom === "number" && Number.isFinite(zoom) && zoom >= 0) {
    // 0 is meaningful — it is the auto-fit sentinel — so the guard is
    // `>= 0` rather than a truthiness check.
    out.zoomPxPerSec = Math.min(zoom, MAX_ZOOM_PX_PER_SEC);
  }

  const sel = view.selection;
  if (Array.isArray(sel) && sel.length === 2) {
    const [start, end] = sel;
    if (
      Number.isFinite(start) &&
      Number.isFinite(end) &&
      start >= 0 &&
      end > start
    ) {
      out.selection = { start, end };
    }
  }

  const play = view.playhead_sec;
  if (typeof play === "number" && Number.isFinite(play) && play >= 0) {
    out.playheadSec = play;
  }

  return out;
}

/**
 * Build the record to persist.
 *
 * Written on the way out rather than accumulated, so what is saved is
 * always the whole current view and never a half-updated one.
 */
export function viewToSave(current: {
  head: string | null;
  zoomPxPerSec: number;
  selection: Selection | null;
  playheadSec: number;
}): ViewState {
  return {
    head: current.head,
    zoom_px_per_sec: current.zoomPxPerSec,
    selection: current.selection
      ? [current.selection.start, current.selection.end]
      : null,
    playhead_sec: current.playheadSec,
  };
}

/**
 * The view to open a project with: its saved view, and for whatever that
 * lacks, the empty view (fit zoom, no selection, playhead at the start).
 *
 * Opening `replace`s the view, but `applyView` sets only what it is given,
 * so a project saved with no selection (or a new one) kept the selection,
 * zoom and playhead of the project that was left, and the chat, Punch and
 * Export acted on a range never chosen in this one (#1455). Launch still
 * uses `viewToApply` with `fill`: nothing of another project is on screen.
 */
export function viewForOpen(view: ViewState | null | undefined): Required<ViewToApply> {
  return { zoomPxPerSec: 0, selection: null, playheadSec: 0, ...viewToApply(view) };
}
