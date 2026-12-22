/**
 * How finely a lane asks the backend for its outline (#1207): about one
 * bucket per 3 px bar, rounded up to a step so a zoom gesture asks again
 * only when it crosses one, and held to `MAX_BUCKETS` for a long file.
 */

import { describe, expect, it } from "vitest";

import { MAX_BUCKETS, PEAKS_STEPS, peaksPerSec } from "../lib/lanePeaks";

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
