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
