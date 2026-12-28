/**
 * A lane's <audio> element never loads.
 *
 * Lanes are pictures; only the mix player plays. In WebKitGTK every media
 * element with a source is a GStreamer pipeline that starts streaming as
 * soon as the source is set, and an edit swaps every lane's source at
 * once. Tearing those pipelines down mid-stream deadlocked the webview in
 * a native run: the main thread waited in `gst_pad_pause_task` while the
 * lanes' source threads blocked on full queues, and the window froze
 * after the assistant's third edit.
 *
 * So a lane's element is created with `preload="none"`, and the lane gives
 * WaveSurfer the backend's peaks and the file's duration, so it draws
 * without fetching or decoding anything and without waiting for metadata
 * the element will never load (#1207).
 */

import { act, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

interface Created {
  options: { media?: HTMLMediaElement; barWidth?: number };
  loads: unknown[][];
}

const { created, peaksCalls } = vi.hoisted(() => ({
  created: [] as Created[],
  peaksCalls: [] as Array<[number, number, number, number]>,
}));

const PEAKS = {
  duration_sec: 3,
  total_buckets: 3,
  start_bucket: 0,
  peaks: [
    [0, 0.5, 1],
    [0, 0.25, 0.5],
  ],
};

vi.mock("../lib/tauri-bridge", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getLanePeaks: vi.fn((track: number, perSec: number, startSec: number, endSec: number) => {
    peaksCalls.push([track, perSec, startSec, endSec]);
    return Promise.resolve(PEAKS);
  }),
}));

vi.mock("wavesurfer.js", async () => {
  const { wavesurferInstance, laneMembers } = await import("./wavesurferStub");
  return {
    default: {
      create: (options: Created["options"]) => {
        const entry: Created = { options, loads: [] };
        created.push(entry);
        return wavesurferInstance({
          load: vi.fn((...args: unknown[]) => {
            entry.loads.push(args);
            return Promise.resolve();
          }),
          getDuration: () => 0,
          ...laneMembers(),
        });
      },
    },
  };
});

import { Timeline } from "../components/Timeline";

/** jsdom measures every element 0 wide; a lane waits for a measured timeline. */
function pinWidth(px: number) {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: px });
}

describe("a lane's media element", () => {
  beforeEach(() => pinWidth(1000));
  afterEach(() => pinWidth(0));

  // An outline asked for before the width is known is at the coarsest step,
  // and asked again at the right one a moment later: two per lane on every
  // open, which a 20-track project on the web spent its allowance on (#1349).
  it("asks for its outline once, after the timeline is measured", async () => {
    pinWidth(0);
    created.length = 0;
    peaksCalls.length = 0;
    render(
      <Timeline
        tracks={[
          {
            index: 0,
            name: "music",
            audioPath: "/tmp/music.wav",
            muted: false,
            clips: [{ start_sec: 0, length_sec: 3, source_path: "/tmp/music.wav", volume_envelope: [] }],
          },
        ]}
      />,
    );
    await new Promise((r) => setTimeout(r, 20));
    expect(peaksCalls).toEqual([]);
    pinWidth(1000);
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await waitFor(() => expect(peaksCalls).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 20));
    expect(peaksCalls).toHaveLength(1);
    expect(peaksCalls[0][1]).toBeGreaterThan(25);
  });

  it("is created not to load, and the lane draws the backend's peaks", async () => {
    created.length = 0;
    peaksCalls.length = 0;
    render(
      <Timeline
        tracks={[{ index: 0, name: "music", audioPath: "/tmp/music.wav", muted: false }]}
      />,
    );

    // The lane is the instance that draws bars; the others are the
    // players, which do load their elements, because they play.
    const lanes = created.filter((c) => c.options.barWidth !== undefined);
    expect(lanes).toHaveLength(1);
    const [lane] = lanes;
    const media = lane.options.media;
    expect(media).toBeInstanceOf(HTMLAudioElement);
    expect(media?.preload).toBe("none");
    for (const player of created.filter((c) => c !== lane)) {
      expect(player.options.media?.preload).not.toBe("none");
    }

    // load(url, peaks, duration): with both, WaveSurfer neither fetches
    // nor decodes, and does not wait for `loadedmetadata` from an element
    // that never loads.
    await waitFor(() => expect(lane.loads).toHaveLength(1));
    expect(peaksCalls.map(([track]) => track)).toEqual([0]);
    const [, perSec, startSec, endSec] = peaksCalls[0];
    expect(perSec).toBeGreaterThan(0);
    // A short session asks from the start for a whole reply's worth.
    expect(startSec).toBe(0);
    expect(endSec).toBeGreaterThan(PEAKS.duration_sec);
    const [url, peaks, duration] = lane.loads[0];
    // No address either: WaveSurfer would hand it to the element, and
    // WebKitGTK cannot play the file's `asset://` address, so every lane
    // ended on a media error and showed it as its load error (#1339).
    expect(url).toBe("");
    expect((peaks as Float32Array[]).map((c) => Array.from(c))).toEqual(PEAKS.peaks);
    expect(duration).toBe(PEAKS.duration_sec);
  });

  it("still decodes while the spectrogram is on, which reads the samples", async () => {
    created.length = 0;
    peaksCalls.length = 0;
    render(
      <Timeline
        spectrogramEnabled
        tracks={[{ index: 0, name: "music", audioPath: "/tmp/music.wav", muted: false }]}
      />,
    );
    const [lane] = created.filter((c) => c.options.barWidth !== undefined);
    await waitFor(() => expect(lane.loads).toHaveLength(1));
    expect(peaksCalls).toEqual([]);
    const [url, peaks, duration] = lane.loads[0];
    // Fetched into a blob, which the element can play on every webview.
    expect(url).not.toBe("");
    expect(peaks).toBeUndefined();
    expect(duration).toBeGreaterThan(0);
  });
});
