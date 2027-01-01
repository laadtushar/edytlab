/**
 * A mix the player's element fails on is reloaded, then reported (#1138).
 *
 * On Linux (WebKitGTK) under CPU load, a freshly rendered preview could
 * fail in the mix player with `MEDIA_ERR_SRC_NOT_SUPPORTED`: the demuxer
 * was handed bytes from the wrong offset of the blob WaveSurfer fetched,
 * though the file on disk was fine. WaveSurfer's `load()` awaits the
 * element's `loadedmetadata` and an element that fails fires `error`
 * instead, so `load()` never settled, the mix players never listened for
 * `error`, and Play stayed disabled with nothing said.
 *
 * `media.load()` on the same element usually recovers it, so the player
 * reloads a bounded number of times and then shows the failure. These
 * tests hold `load()` unsettled, as the real one is on this input, and
 * drive the element's `error` the way WaveSurfer forwards it.
 */

import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { PlayerEntry } from "./wavesurferStub";

const { players, pending, MIX, MIX_URL } = vi.hoisted(() => {
  const MIX = "/proj/.audiograph/previews/aaa.wav";
  return {
    players: [] as PlayerEntry[],
    // The mix player's load, held open: resolved when its element recovers.
    pending: { resolve: null as (() => void) | null },
    MIX,
    MIX_URL: `http://127.0.0.1:1/media/file?p=${encodeURIComponent(MIX)}`,
  };
});

vi.mock("wavesurfer.js", async () => {
  const { eventedPlayer } = await import("./wavesurferStub");
  return {
    default: {
      create: () =>
        eventedPlayer(players, (url) =>
          url === MIX_URL
            ? new Promise<void>((resolve) => {
                pending.resolve = resolve;
              })
            : Promise.resolve(),
        ),
    },
  };
});

import { Timeline } from "../components/Timeline";

const TRACKS = [{ index: 0, name: "voice", audioPath: "/tmp/voice.wav", muted: false }];

/** The player the mix is loading onto, and its `<audio>` element. */
function mixPlayer() {
  const player = players.find((p) => p.url === MIX_URL);
  if (!player) throw new Error("no player was asked for the mix");
  // The first load goes to side 1: side 0 is the one the transport holds.
  const media = document.querySelector<HTMLAudioElement>('audio[data-mix-side="1"]');
  if (!media) throw new Error("no mix element for side 1");
  return { player, media };
}

/** What the element holds after WebKitGTK's failure, and what it reports. */
function failElement(player: PlayerEntry, media: HTMLAudioElement) {
  const error = { code: 4, message: "Stream is no RIFF stream" } as MediaError;
  Object.defineProperty(media, "error", { value: error, configurable: true });
  act(() => player.emit("error", error));
}

function recoverElement(media: HTMLAudioElement) {
  Object.defineProperty(media, "error", { value: null, configurable: true });
  act(() => pending.resolve?.());
}

const playButton = () => screen.getByTestId("play-pause-button") as HTMLButtonElement;
const mixError = () => screen.queryByTestId("timeline-mix-error");

let reload: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  players.length = 0;
  pending.resolve = null;
  // jsdom does not implement `load()`; the spy is the element's reload.
  reload = vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
});

afterEach(() => {
  reload.mockRestore();
});

describe("a mix whose element fails to load", () => {
  it("reloads the element, and plays once it recovers", async () => {
    render(<Timeline tracks={TRACKS} mixPath={MIX} />);
    await waitFor(() => expect(players.some((p) => p.url === MIX_URL)).toBe(true));
    const { player, media } = mixPlayer();
    expect(playButton().disabled, "nothing has loaded yet").toBe(true);

    failElement(player, media);
    expect(reload).toHaveBeenCalledTimes(1);
    expect(reload.mock.contexts[0]).toBe(media);
    expect(mixError(), "a failure being retried is not shown").toBeNull();

    // The reload brings the `loadedmetadata` WaveSurfer was waiting for.
    recoverElement(media);
    await waitFor(() => expect(playButton().disabled).toBe(false));
    expect(mixError()).toBeNull();
  });

  it("shows the failure once the retries are spent, instead of a dead Play", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    render(<Timeline tracks={TRACKS} mixPath={MIX} />);
    await waitFor(() => expect(players.some((p) => p.url === MIX_URL)).toBe(true));
    const { player, media } = mixPlayer();

    for (let i = 0; i < 3; i++) failElement(player, media);
    expect(reload).toHaveBeenCalledTimes(3);
    expect(mixError()).toBeNull();

    failElement(player, media);
    expect(reload, "the retries are bounded").toHaveBeenCalledTimes(3);
    // The code is for the log, not the person.
    expect(log).toHaveBeenCalledWith("could not load the mix:", expect.stringMatching(/^media error 4/));
    expect(mixError()?.textContent).not.toContain("media error");
    await waitFor(() =>
      expect(mixError()?.textContent).toContain("Couldn't play the preview. Press Preview to render it again."),
    );
  });

  it("leaves a failed fetch to the load's own rejection", async () => {
    // A fetch that fails rejects `load()` and emits `error` too, with the
    // element holding no error. The rejection's handler owns that case
    // (#607 renders a missing file again), so the event reloads nothing.
    render(<Timeline tracks={TRACKS} mixPath={MIX} />);
    await waitFor(() => expect(players.some((p) => p.url === MIX_URL)).toBe(true));
    const { player } = mixPlayer();

    act(() => player.emit("error", new Error(`Failed to fetch ${MIX_URL}: 500 ()`)));
    expect(reload).not.toHaveBeenCalled();
    expect(mixError()).toBeNull();
  });

  it("stops listening once the mix has moved on", async () => {
    const { rerender } = render(<Timeline tracks={TRACKS} mixPath={MIX} />);
    await waitFor(() => expect(players.some((p) => p.url === MIX_URL)).toBe(true));
    const { player, media } = mixPlayer();

    rerender(<Timeline tracks={TRACKS} mixPath={null} />);
    for (let i = 0; i < 4; i++) failElement(player, media);
    expect(reload).not.toHaveBeenCalled();
    expect(mixError()).toBeNull();
  });
});
