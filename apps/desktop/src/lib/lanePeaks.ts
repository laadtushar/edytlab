/**
 * How finely a lane asks for its outline (#1207).
 *
 * A lane draws a bar every 3 px (2 px wide, 1 px gap), so it needs about
 * `pxPerSec / 3` buckets a second. The answer is rounded up to a step from
 * a short list, so a zoom gesture asks again only when it crosses a step,
 * and the backend's cache answers the asks that repeat. A long file is
 * held to `MAX_BUCKETS` buckets a channel, so the answer stays a few MB:
 * at the closest zooms the bars of an hour-long lane are then wider than
 * the audio's detail, which is the trade for not decoding it here.
 */

export const PEAKS_STEPS = [25, 50, 100, 200, 400, 800] as const;
export const MAX_BUCKETS = 1_000_000;

export function peaksPerSec(pxPerSec: number, durationSec: number): number {
  const wanted = Number.isFinite(pxPerSec) && pxPerSec > 0 ? pxPerSec / 3 : PEAKS_STEPS[0];
  let i = PEAKS_STEPS.findIndex((s) => s >= wanted);
  if (i < 0) i = PEAKS_STEPS.length - 1;
  while (i > 0 && durationSec * PEAKS_STEPS[i] > MAX_BUCKETS) i--;
  return PEAKS_STEPS[i];
}

/**
 * Most buckets a channel one `get_lane_peaks` reply holds: the backend's
 * `MAX_WINDOW_BUCKETS` (`crates/app-core/src/commands/tracks.rs`, #1245).
 */
export const MAX_WINDOW_BUCKETS = 200_000;

/** The seconds a lane has asked for, at `perSec` buckets a second. */
export interface PeaksSpan {
  perSec: number;
  start: number;
  end: number;
}

/**
 * The span a lane should hold for `viewport` at `perSec`: `prev` while it
 * still covers what the lane shows, so scrolling inside it asks nothing.
 *
 * A session short enough for one reply asks from zero to the cap, which
 * covers every lane whole. A longer one asks for a reply's worth of
 * seconds centred on the view, so the view can scroll half a reply either
 * way before the lane asks again.
 */
export function nextPeaksSpan(
  prev: PeaksSpan | null,
  viewport: { durationSec: number; widthPx: number; pxPerSec: number; scrollSec: number },
  perSec: number,
): PeaksSpan {
  const capSec = MAX_WINDOW_BUCKETS / perSec;
  const duration = Math.max(0, viewport.durationSec);
  const visible =
    viewport.pxPerSec > 0 && viewport.widthPx > 0 ? viewport.widthPx / viewport.pxPerSec : duration;
  const from = Math.max(0, viewport.scrollSec);
  // Past the end of the session there is nothing to draw.
  const to = Math.max(from, Math.min(from + visible, duration));
  if (prev && prev.perSec === perSec && prev.start <= from && to <= prev.end) return prev;
  if (duration <= capSec) return { perSec, start: 0, end: capSec };
  const start = Math.min(Math.max(0, (from + to) / 2 - capSec / 2), duration - capSec);
  return { perSec, start, end: start + capSec };
}

/**
 * A reply laid into the whole outline's length, zeros outside it: what
 * WaveSurfer is handed, as it stretches its peaks across the duration.
 */
export function placeWindow(w: {
  total_buckets: number;
  start_bucket: number;
  peaks: number[][];
}): Float32Array[] {
  return w.peaks.map((c) => {
    const whole = new Float32Array(w.total_buckets);
    whole.set(c.slice(0, Math.max(0, w.total_buckets - w.start_bucket)), w.start_bucket);
    return whole;
  });
}
