/**
 * I and O select from the playhead, and single-key shortcuts can be turned
 * off (#1456). The real `App` runs with only the IPC boundary and the
 * player replaced; the player's time is set by the test. The browser run
 * of the same keys is `e2e/keyboard-selection.spec.ts`.
 */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

const player = vi.hoisted(() => ({ now: 0 }));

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
          getCurrentTime: () => player.now,
          setTime: vi.fn(),
          ...laneMembers(),
        });
      },
    },
  };
});

import { type Args, appAnswer, bootIpc, quiet, voiceTrack } from "./appHarness";
import App from "../App";
import { setSingleKeyShortcutsOn } from "../lib/singleKeyShortcuts";

const HEAD = (1).toString(16).padStart(64, "0");
const MIX = `/proj/.audiograph/previews/${HEAD}.wav`;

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
      default:
        return appAnswer(cmd);
    }
  },
};

afterEach(() => {
  cleanup();
  clearMocks();
  setSingleKeyShortcutsOn(true);
  localStorage.clear();
  player.now = 0;
  vi.restoreAllMocks();
});

async function boot(): Promise<void> {
  bootIpc(backend);
  render(<App />);
  await screen.findByTestId("timeline-lane-mute");
  fireEvent.click(screen.getByTestId("render-preview-button"));
  await quiet(backend);
}

const press = (key: string, target: Element | Window = window, mods: Partial<KeyboardEventInit> = {}) =>
  fireEvent.keyDown(target, { key, ...mods });
const selection = () => screen.queryByTestId("status-bar-selection")?.textContent ?? null;

describe("I and O (#1456)", () => {
  it("set the selection's start and end at the playhead", async () => {
    await boot();
    player.now = 2;
    press("i");
    await waitFor(() => expect(selection()).toContain("0:02.00 → 0:10.00"));
    player.now = 5;
    press("O");
    await waitFor(() => expect(selection()).toContain("0:02.00 → 0:05.00"));
    // A range of no length is not made: O at zero changes nothing.
    player.now = 0;
    press("o");
    expect(selection()).toContain("0:02.00 → 0:05.00");
    // A chord is not I.
    player.now = 1;
    press("i", window, { ctrlKey: true });
    expect(selection()).toContain("0:02.00 → 0:05.00");
  });

  it("do nothing while a dropdown has focus", async () => {
    await boot();
    const list = document.createElement("select");
    document.body.append(list);
    player.now = 3;
    press("i", list);
    expect(selection()).toBeNull();
    list.remove();
  });
});

describe("a key a focused control already answered (#1455)", () => {
  it("is left to that control", async () => {
    await boot();
    player.now = 3;
    // A clip chip or an automation point prevents the default of the arrow
    // it moves by; the window sees the same event afterwards.
    const chip = document.createElement("button");
    document.body.append(chip);
    chip.addEventListener("keydown", (e) => e.preventDefault());
    press("i", chip);
    expect(selection()).toBeNull();
    chip.remove();
    press("i");
    await waitFor(() => expect(selection()).toContain("0:03.00"));
  });
});

describe("the single-key shortcuts switch (#1456)", () => {
  it("turns character keys off, and Ctrl+/ still opens the overlay", async () => {
    await boot();
    press("?");
    const toggle = await screen.findByTestId("shortcuts-single-key-toggle");
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
    expect(toggle).not.toBeChecked();
    press("Escape");
    await waitFor(() => expect(screen.queryByTestId("shortcuts-single-key-toggle")).toBeNull());

    player.now = 4;
    press("i");
    press("?");
    expect(selection()).toBeNull();
    expect(screen.queryByTestId("shortcuts-overlay")).toBeNull();

    press("/", window, { ctrlKey: true });
    expect(await screen.findByTestId("shortcuts-single-key-toggle")).not.toBeChecked();
  });
});
