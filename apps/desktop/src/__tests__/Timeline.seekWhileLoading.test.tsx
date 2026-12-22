/**
 * A seek made while the mix loads is kept, not dropped (#1274).
 *
 * The mix player has no duration from the moment it holds the file until
 * `loadedmetadata`, and `seekTo` returned on a zero duration. A click on
 * a lane just after Preview did nothing, with every playhead left where
 * it was. CI showed it on a slow runner (e2e `transport.spec.ts`, PR
 * 1242).
 *
 * Here the mix's load is held, as a slow `loadedmetadata` holds it, and
 * the seek comes before it lands.
 */

import { act, fireEvent, render, screen } from "@testing-library/react";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";

const { instances } = vi.hoisted(() => {
  const instances: {
    url: string | null;
    loaded: boolean;
    finish: () => void;
    fail: (err: unknown) => void;
    setTime: ReturnType<typeof vi.fn>;
  }[] = [];
  return { instances };
});

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  convertFileSrc: (path: string) => `asset://${path}`,
}));

vi.mock("wavesurfer.js", async () => {
  const { wavesurferInstance, onDecode } = await import("./wavesurferStub");
  return {
    default: {
      create: () => {
        const entry = {
          url: null as string | null,
          loaded: false,
          finish: () => {},
          fail: (_err: unknown) => {},
          setTime: vi.fn(),
        };
        instances.push(entry);
        return wavesurferInstance({
          on: onDecode(),
          load: vi.fn(
            (url: string) =>
              new Promise<void>((resolve, reject) => {
                entry.url = url;
                entry.finish = () => {
                  entry.loaded = true;
                  resolve();
                };
                entry.fail = reject;
              }),
          ),
          play: vi.fn(() => Promise.resolve()),
          setTime: entry.setTime,
          // No duration until the load lands, as with a real element
          // before `loadedmetadata`.
          getDuration: () => (entry.loaded ? 60 : 0),
        });
      },
    },
  };
});

import { Timeline, type TimelineHandle } from "../components/Timeline";

const PANE_WIDTH = 600;
const clip = (path: string) => ({
  start_sec: 0,
  length_sec: 60,
  source_path: path,
  volume_envelope: [],
});
/** Two tracks, the session 60 s long: 10 px a second at fit. */
const TRACKS = [
  { index: 0, name: "voice", audioPath: "/tmp/voice.wav", muted: false, clips: [clip("/tmp/voice.wav")] },
  { index: 1, name: "music", audioPath: "/tmp/music.wav", muted: false, clips: [clip("/tmp/music.wav")] },
];

/** jsdom lays nothing out; give every surface the pane's width. */
function pinWidth() {
  Object.defineProperty(HTMLElement.prototype, "getBoundingClientRect", {
    configurable: true,
    value() {
      return {
        left: 0,
        top: 0,
        right: PANE_WIDTH,
        bottom: 92,
        width: PANE_WIDTH,
        height: 92,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      };
    },
  });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    value: PANE_WIDTH,
  });
}

const playheads = () =>
  screen.getAllByTestId("timeline-playhead").map((h) => Number(h.dataset.playheadSec));

async function setup() {
  pinWidth();
  instances.length = 0;
  const ref = createRef<TimelineHandle>();
  const view = render(<Timeline ref={ref} tracks={TRACKS} mixPath="/tmp/mix.wav" />);
  await act(async () => {});
  const players = instances.slice(-2);
  const mix = players.find((p) => p.url !== null);
  if (!mix) throw new Error("the mix never started loading");
  return { ref, mix, players, view };
}

const land = async (mix: { finish: () => void }) => {
  await act(async () => {
    mix.finish();
  });
};

describe("a seek while the mix loads (#1274)", () => {
  it("lands when the duration is known", async () => {
    const { ref, mix } = await setup();
    ref.current?.seekTo(12.5);
    expect(mix.setTime, "nothing to seek yet").not.toHaveBeenCalled();
    await land(mix);
    expect(mix.setTime).toHaveBeenLastCalledWith(12.5);
  });

  it("moves every playhead at once, on a click on a lane", async () => {
    const { mix } = await setup();
    expect(playheads()).toEqual([0, 0]);
    const lane = screen.getAllByTestId("timeline-lane-surface")[1];
    fireEvent.mouseDown(lane, { button: 0, clientX: 125, clientY: 40 });
    fireEvent.mouseUp(window, { clientX: 125, clientY: 40 });
    expect(playheads()).toEqual([12.5, 12.5]);
    await land(mix);
    expect(mix.setTime).toHaveBeenLastCalledWith(12.5);
  });

  it("keeps only the last one, clamped to the mix", async () => {
    const { ref, mix } = await setup();
    ref.current?.seekTo(5);
    ref.current?.seekTo(90);
    await land(mix);
    expect(mix.setTime).toHaveBeenCalledTimes(1);
    expect(mix.setTime).toHaveBeenLastCalledWith(60);
  });

  it("counts a nudge from the seek already kept", async () => {
    const { ref, mix } = await setup();
    ref.current?.seekTo(10);
    ref.current?.seekBy(2);
    ref.current?.seekBy(-20);
    ref.current?.seekBy(3);
    await land(mix);
    expect(mix.setTime).toHaveBeenLastCalledWith(3);
  });

  it("is dropped when the mix fails to load", async () => {
    const { ref, mix, players } = await setup();
    ref.current?.seekTo(12.5);
    await act(async () => {
      mix.fail(new Error("gone"));
    });
    for (const p of players) expect(p.setTime).not.toHaveBeenCalled();
  });

  it("does nothing with no mix to load, as before", async () => {
    pinWidth();
    instances.length = 0;
    const ref = createRef<TimelineHandle>();
    render(<Timeline ref={ref} tracks={TRACKS} mixPath={null} />);
    await act(async () => {});
    act(() => ref.current?.seekTo(12.5));
    expect(playheads()).toEqual([0, 0]);
  });
});
