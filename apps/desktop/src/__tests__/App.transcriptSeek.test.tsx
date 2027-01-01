/**
 * A double-click on a transcript word seeks the transport (#1458).
 *
 * The Transcript tab used to unmount the timeline, which holds the
 * transport, so the pane's `onSeek` reached a null ref and did nothing.
 * The timeline now stays mounted behind the tab. The real `App` runs with
 * only the IPC boundary and the player replaced; the player records where
 * it was asked to go.
 */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

const { seeks } = vi.hoisted(() => ({ seeks: [] as number[] }));

vi.mock("wavesurfer.js", async () => {
  const { wavesurferInstance, laneMembers } = await import("./wavesurferStub");
  return {
    default: {
      create: () => {
        let url: string | null = null;
        return wavesurferInstance({
          load: vi.fn((next: string) => {
            url = next;
            return Promise.resolve();
          }),
          play: vi.fn(() => Promise.resolve()),
          isPlaying: () => false,
          getDuration: () => (url ? 10 : 0),
          setTime: vi.fn((t: number) => {
            if (url) seeks.push(t);
          }),
          ...laneMembers(),
        });
      },
    },
  };
});

import { type Args, appAnswer, bootIpc, quiet, voiceTrack } from "./appHarness";
import App from "../App";

const HEAD = (1).toString(16).padStart(64, "0");
const MIX = `/proj/.audiograph/previews/${HEAD}.wav`;
const WORDS = ["So,", "um", "this", "works."].map((text, i) => ({
  text,
  start_sec: i * 1.5,
  end_sec: i * 1.5 + 0.8,
  confidence: 0.9,
}));

const backend = {
  calls: 0,
  handle: (cmd: string, _args: Args = {}): unknown => {
    backend.calls++;
    switch (cmd) {
      case "render_preview":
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
      case "get_transcript":
        return { words: WORDS, source: { kind: "track", track: 0 } };
      default:
        return appAnswer(cmd);
    }
  },
};

afterEach(() => {
  cleanup();
  clearMocks();
  seeks.length = 0;
  vi.restoreAllMocks();
});

describe("the Transcript tab (#1458)", () => {
  it("seeks the transport to a word that is double-clicked", async () => {
    bootIpc(backend);
    render(<App />);
    await screen.findByTestId("timeline-lane-mute");
    fireEvent.click(screen.getByTestId("render-preview-button"));
    await quiet(backend);

    fireEvent.click(screen.getByTestId("tab-transcript"));
    const words = await screen.findAllByTestId("transcript-word");
    expect(words).toHaveLength(4);
    fireEvent.doubleClick(words[2]);

    await waitFor(() => expect(seeks).toContain(3));
  });

  it("keeps the timeline behind it, hidden from pointer, keys and readers", async () => {
    bootIpc(backend);
    render(<App />);
    await screen.findByTestId("timeline-lane-mute");
    const holder = screen.getByTestId("timeline-holder");
    expect(holder).not.toHaveAttribute("inert");

    fireEvent.click(screen.getByTestId("tab-transcript"));
    await screen.findAllByTestId("transcript-word");
    expect(screen.getByTestId("timeline-holder")).toBe(holder);
    expect(holder).toHaveAttribute("inert");
    expect(holder).toHaveClass("invisible", "opacity-0");

    fireEvent.click(screen.getByTestId("tab-timeline"));
    await waitFor(() => expect(holder).not.toHaveAttribute("inert"));
    expect(holder).not.toHaveClass("invisible");
    expect(holder).not.toHaveClass("opacity-0");
  });
});
