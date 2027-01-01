/**
 * A time selection made from the keyboard (#1456 item 3).
 *
 * Dragging on the timeline was the only way to make a range, so a keyboard
 * user could not reach Export selection, Punch in or Zoom to selection. I
 * and O set the start and the end at the playhead, the keys video and audio
 * editors use for in and out points.
 *
 * Each key moves one edge and keeps the other where it makes sense: I keeps
 * the end if it is still after the new start, otherwise the range runs to
 * the end of the session; O keeps the start if it is still before the new
 * end, otherwise the range runs from zero. A range of no length is not a
 * selection, so a key that would make one changes nothing (`null`).
 */

import type { Selection } from "../components/Timeline";

/** The selection after I: it starts at `at`. */
export function selectionWithStart(
  current: Selection | null,
  at: number,
  duration: number,
): Selection | null {
  if (!Number.isFinite(at) || !Number.isFinite(duration)) return null;
  const start = Math.max(0, at);
  const end = current && current.end > start ? current.end : duration;
  return end > start ? { start, end } : null;
}

/** The selection after O: it ends at `at`. */
export function selectionWithEnd(current: Selection | null, at: number): Selection | null {
  if (!Number.isFinite(at)) return null;
  const end = at;
  const start = current && current.start < end ? current.start : 0;
  return end > start ? { start, end } : null;
}
