// @vitest-environment node
/**
 * How finely a lane asks the backend for its outline (#1207): about one
 * bucket per 3 px bar, rounded up to a step so a zoom gesture asks again
 * only when it crosses one, and held to `MAX_BUCKETS` for a long file.
 */

import { describe, expect, it } from "vitest";

import {
  MAX_BUCKETS,
  MAX_WINDOW_BUCKETS,
  PEAKS_STEPS,
  nextPeaksSpan,
  peaksPerSec,
  placeWindow,
} from "../lib/lanePeaks";

describe("peaksPerSec", () => {
  it("asks for about one bucket per bar, rounded up to a step", () => {
    expect(peaksPerSec(50, 60)).toBe(25);
    expect(peaksPerSec(75, 60)).toBe(25);
    expect(peaksPerSec(76, 60)).toBe(50);
    expect(peaksPerSec(300, 60)).toBe(100);
    expect(peaksPerSec(1200, 60)).toBe(400);
  });

  it("stops at the finest step however close the zoom", () => {
    expect(peaksPerSec(100_000, 60)).toBe(PEAKS_STEPS[PEAKS_STEPS.length - 1]);
  });

  it("asks for the coarsest step for a zoom it cannot read", () => {
    expect(peaksPerSec(0, 60)).toBe(PEAKS_STEPS[0]);
    expect(peaksPerSec(Number.NaN, 60)).toBe(PEAKS_STEPS[0]);
  });

  it("holds an hour-long file to the bucket budget", () => {
    const hour = 3600;
    const step = peaksPerSec(100_000, hour);
    expect(hour * step).toBeLessThanOrEqual(MAX_BUCKETS);
    expect(step).toBe(200);
  });

  it("never goes below the coarsest step, even past the budget", () => {
    expect(peaksPerSec(100_000, 10 * 24 * 3600)).toBe(PEAKS_STEPS[0]);
  });
});

describe("nextPeaksSpan (#1245)", () => {
  const view = (durationSec: number, scrollSec: number) => ({
    durationSec,
    widthPx: 1000,
    pxPerSec: 100,
    scrollSec,
  });

  it("asks a short session from zero for a whole reply, and keeps it while scrolling", () => {
    const span = nextPeaksSpan(null, view(600, 0), 50);
    expect(span).toEqual({ perSec: 50, start: 0, end: MAX_WINDOW_BUCKETS / 50 });
    expect(nextPeaksSpan(span, view(600, 590), 50)).toBe(span);
  });

  it("asks again at a new rate", () => {
    const span = nextPeaksSpan(null, view(600, 0), 50);
    expect(nextPeaksSpan(span, view(600, 0), 100).perSec).toBe(100);
  });

  it("centres a long session's reply on the view and holds it to the cap", () => {
    const hour = 3600;
    const span = nextPeaksSpan(null, view(hour, 1800), 200);
    const cap = MAX_WINDOW_BUCKETS / 200;
    expect(span.end - span.start).toBeCloseTo(cap);
    expect(span.start).toBeLessThanOrEqual(1800);
    expect(span.end).toBeGreaterThanOrEqual(1810);
    // Inside it, nothing new; past it, a new span around the new view.
    expect(nextPeaksSpan(span, view(hour, span.start + 1), 200)).toBe(span);
    const next = nextPeaksSpan(span, view(hour, span.end), 200);
    expect(next).not.toBe(span);
    expect(next.start).toBeLessThanOrEqual(span.end);
    expect(next.end).toBeGreaterThanOrEqual(span.end + 10);
  });

  it("keeps a long session's reply inside the audio at either end", () => {
    const hour = 3600;
    expect(nextPeaksSpan(null, view(hour, 0), 200).start).toBe(0);
    const end = nextPeaksSpan(null, view(hour, hour - 5), 200);
    expect(end.end).toBeCloseTo(hour);
  });
});

describe("placeWindow (#1245)", () => {
  it("lays a reply at its bucket in the whole outline's length", () => {
    const placed = placeWindow({
      total_buckets: 6,
      start_bucket: 2,
      peaks: [
        [0.5, 1, 0.25],
        [0.1, 0.2, 0.3],
      ],
    });
    expect(placed.map((c) => Array.from(c))).toEqual([
      [0, 0, 0.5, 1, 0.25, 0],
      [0, 0, Math.fround(0.1), Math.fround(0.2), Math.fround(0.3), 0],
    ]);
  });

  it("drops anything a reply holds past the outline's end", () => {
    const [c] = placeWindow({ total_buckets: 3, start_bucket: 2, peaks: [[1, 1, 1]] });
    expect(Array.from(c)).toEqual([0, 0, 1]);
  });
});
