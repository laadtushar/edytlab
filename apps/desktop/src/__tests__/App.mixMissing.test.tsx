/**
 * The window asks for its mix again when the cache has lost the file (#607).
 *
 * The transport plays `render_preview`'s file, an entry in the project's
 * preview cache. The backend holds the entry the window plays, so the
 * agent's renders cannot evict it; this is the second line, for a file that
 * is gone anyway (a cache cleared by hand) when the player reads it. The
 * Graph and Transcript tabs no longer unmount the timeline (#1458), so a
 * tab switch reads nothing again; the loss shows up at a load, here the
 * first one, and mid-play as the element's error, which takes the same path. The timeline reports a load that failed
 * because the file is missing (`Timeline.mixMissing.test.tsx`), and App
 * answers it with the window's own render, `handleRenderPreview`, so what
 * is asked of the backend is `render_preview` for the node shown: once for
 * the loss, not once per load.
 *
 * The real `App` runs with only the IPC boundary and the player replaced.
 * The player answers a load by the file's state, as the media server does
 * (404 for a file that is not there), and the backend's `render_preview`
 * puts the file back or not, as a test says. The real thing, in Chromium,
 * is `e2e/mix-evicted.spec.ts`.
 */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

const { files } = vi.hoisted(() => {
  // What the media server would answer for each url: nothing listed is a file.
  const files = {
    /** Urls whose file is gone, with the status the protocol answers. */
    gone: new Map<string, number>(),
    /** Every url a mix player was asked to load, in order. */
    loads: [] as string[],
  };
  return { files };
});

vi.mock("wavesurfer.js", async () => {
  const { wavesurferInstance, laneMembers } = await import("./wavesurferStub");
  return {
    default: {
      create: () => {
        let url: string | null = null;
        return wavesurferInstance({
          load: vi.fn((next: string) => {
            url = next;
            files.loads.push(next);
            const status = files.gone.get(next);
            return status === undefined
              ? Promise.resolve()
              : Promise.reject(new Error(`Failed to fetch ${next}: ${status} ()`));
          }),
          play: vi.fn(() => Promise.resolve()),
          isPlaying: () => false,
          getDuration: () => (url ? 10 : 0),
          ...laneMembers(),
        });
      },
    },
  };
});

import { type Args, appAnswer, bootIpc, quiet, voiceTrack } from "./appHarness";
import App from "../App";
import { mediaFileUrl } from "./mediaBase";

const HEAD = (1).toString(16).padStart(64, "0");
/** Named after the node, as the real one is. */
const MIX = `/proj/.audiograph/previews/${HEAD}.wav`;
const MIX_URL = mediaFileUrl(MIX);

class Backend {
  /** What a render does to the file: put it back, or leave it as it is. */
  rewrites = true;
  /** Renders that name the file without writing it, before `rewrites` applies. */
  skipWrites = 0;
  readonly sent: { cmd: string; args: Args }[] = [];
  calls = 0;

  handle = (cmd: string, args: Args = {}): unknown => {
    this.calls++;
    this.sent.push({ cmd, args });
    switch (cmd) {
      case "render_preview":
        if (this.skipWrites > 0) this.skipWrites--;
        else if (this.rewrites) files.gone.delete(MIX_URL);
        return MIX;
      case "get_session_head":
        return HEAD;
      case "get_render_warnings":
        return [];
      case "save_head_trail":
        return null;
      case "get_head_trail":
        return { head: null, trail: [], redo: [] };
      case "list_tracks":
        return [voiceTrack()];
      default:
        return appAnswer(cmd);
    }
  };

  renders(): Args[] {
    return this.sent.filter((s) => s.cmd === "render_preview").map((s) => s.args);
  }
}

const loadsOfMix = () => files.loads.filter((u) => u === MIX_URL).length;
const mixError = () => screen.queryByTestId("timeline-mix-error");

/** Open the app, press Preview, and wait for the mix to have loaded. */
async function previewed(backend: Backend) {
  bootIpc(backend);
  render(<App />);
  await screen.findByTestId("timeline-lane-mute");
  await quiet(backend);

  fireEvent.click(screen.getByTestId("render-preview-button"));
  await waitFor(() => expect(loadsOfMix()).toBeGreaterThan(0));
  await quiet(backend);
  expect(backend.renders()).toEqual([{ node: HEAD }]);
  expect(mixError()).toBeNull();
}

/**
 * Open the app and press Preview with the mix's file gone, answering
 * `status` for it: the first render names the file without writing it.
 */
async function previewedWithMixGone(backend: Backend, status: number) {
  bootIpc(backend);
  render(<App />);
  await screen.findByTestId("timeline-lane-mute");
  await quiet(backend);
  files.gone.set(MIX_URL, status);
  backend.skipWrites = 1;

  fireEvent.click(screen.getByTestId("render-preview-button"));
  await waitFor(() => expect(loadsOfMix()).toBeGreaterThan(0));
}

/** Away to the Transcript tab and back: the timeline stays mounted (#1458). */
async function switchTabsAndBack(backend: Backend) {
  fireEvent.click(screen.getByTestId("tab-transcript"));
  await screen.findByTestId("transcript-empty");
  fireEvent.click(screen.getByTestId("tab-timeline"));
  await waitFor(() => expect(screen.queryByTestId("transcript-empty")).toBeNull());
  await quiet(backend);
}

afterEach(() => {
  cleanup();
  clearMocks();
  files.gone.clear();
  files.loads.length = 0;
  vi.restoreAllMocks();
});

describe("a mix the cache lost", () => {
  it("is rendered again, and loaded", async () => {
    const backend = new Backend();
    await previewedWithMixGone(backend, 404);

    // Waited for, not read at once: the load that finds the file gone and
    // the render it asks for are answers that React draws on its own schedule.
    await waitFor(() =>
      expect(backend.renders(), "the loss is one render of the node shown").toEqual([
        { node: HEAD },
        { node: HEAD },
      ]),
    );
    await waitFor(() => expect(loadsOfMix(), "the lost load, and the load of what was rendered").toBe(2));
    await quiet(backend);
    expect(mixError()).toBeNull();
    expect(backend.renders()).toHaveLength(2);
  });

  it("is an error after one try when the render does not bring the file back", async () => {
    const backend = new Backend();
    backend.rewrites = false;
    await previewedWithMixGone(backend, 404);
    await quiet(backend);

    await waitFor(() => expect(mixError()).not.toBeNull());
    expect(mixError()!.textContent).toMatch(/Could not load the mix/);
    expect(backend.renders(), "one try, and no loop").toHaveLength(2);
  });

  it("is not rendered again for a failure that is not a lost file", async () => {
    const backend = new Backend();
    await previewedWithMixGone(backend, 403);

    await waitFor(() => expect(mixError()).not.toBeNull());
    expect(mixError()!.textContent).toMatch(/Could not load the mix/);
    expect(backend.renders(), "a refused path is not repaired by rendering").toEqual([{ node: HEAD }]);
  });
});

describe("a tab switch (#1458)", () => {
  it("keeps the mix: it is not read again, nor rendered", async () => {
    const backend = new Backend();
    await previewed(backend);
    const before = loadsOfMix();

    await switchTabsAndBack(backend);

    expect(loadsOfMix() - before, "the timeline stayed mounted").toBe(0);
    expect(backend.renders()).toEqual([{ node: HEAD }]);
    expect(mixError()).toBeNull();
  });
});
