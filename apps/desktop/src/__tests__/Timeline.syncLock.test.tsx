/**
 * The sync-lock toggle (#170 §3).
 *
 * The acceptance asks for the state to be *visible*, not parked in a
 * menu — because sync-lock silently changes what the next cut does, and
 * a mode you cannot see is worse than no mode at all. So these tests
 * are about the control saying what it is: pressed when on, not pressed
 * when off, and reporting the state it is moving *to* when clicked.
 */

import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("wavesurfer.js", async () => {
  const { wavesurferWith } = await import("./wavesurferStub");
  return wavesurferWith(() => ({
    getDuration: () => 0,
    getDecodedData: () => null,
  }));
});

import { Timeline } from "../components/Timeline";

const TRACKS = [
  {
    index: 0,
    name: "host",
    audioPath: "/tmp/host.wav",
    muted: false,
    clips: [
      {
        start_sec: 0,
        length_sec: 10,
        source_path: "/tmp/host.wav",
        volume_envelope: [],
      },
    ],
  },
  {
    index: 1,
    name: "guest",
    audioPath: "/tmp/guest.wav",
    muted: false,
    clips: [
      {
        start_sec: 0,
        length_sec: 10,
        source_path: "/tmp/guest.wav",
        volume_envelope: [],
      },
    ],
  },
];

describe("sync-lock toggle", () => {
  it("is off and says so when the session has it off", () => {
    render(<Timeline tracks={TRACKS} syncLock={false} />);
    const btn = screen.getByTestId("sync-lock-btn");
    expect(btn.getAttribute("aria-pressed")).toBe("false");
    expect(btn.getAttribute("aria-label")).toBe("Sync-lock");
  });

  it("reads as pressed when the session has it on", () => {
    render(<Timeline tracks={TRACKS} syncLock={true} />);
    const btn = screen.getByTestId("sync-lock-btn");
    expect(btn.getAttribute("aria-pressed")).toBe("true");
    expect(btn.getAttribute("aria-label")).toBe("Sync-lock");
  });

  it("asks for the opposite of what it currently shows", () => {
    const onChange = vi.fn();
    const { rerender } = render(
      <Timeline tracks={TRACKS} syncLock={false} onSyncLockChange={onChange} />,
    );
    fireEvent.click(screen.getByTestId("sync-lock-btn"));
    expect(onChange).toHaveBeenCalledWith(true);

    rerender(
      <Timeline tracks={TRACKS} syncLock={true} onSyncLockChange={onChange} />,
    );
    fireEvent.click(screen.getByTestId("sync-lock-btn"));
    expect(onChange).toHaveBeenLastCalledWith(false);
  });

  /**
   * The state is the session's, not the button's. Clicking must not
   * flip the visual on its own — the session says whether it took, and
   * undo past a sync-lock node has to be able to move it back.
   */
  it("does not change its own appearance without the session agreeing", () => {
    render(<Timeline tracks={TRACKS} syncLock={false} onSyncLockChange={vi.fn()} />);
    const btn = screen.getByTestId("sync-lock-btn");
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-pressed")).toBe("false");
  });
});

describe("the toolbar's names and states (#1456)", () => {
  it("names every glyph button in words", () => {
    render(<Timeline tracks={TRACKS} />);
    for (const name of [
      "Zoom out",
      "Zoom in",
      "Shrink waveform vertically",
      "Magnify waveform vertically",
      "Zoom to selection",
      "Fit to window",
      "Sync-lock",
      "Snap to zero crossings",
      "Loop",
      "Spectrogram",
    ]) {
      expect(screen.getByRole("button", { name })).toBeTruthy();
    }
  });

  it("says whether loop and spectrogram are on", () => {
    render(<Timeline tracks={TRACKS} loop={true} spectrogramEnabled={false} />);
    expect(screen.getByTestId("loop-btn").getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("spectrogram-btn").getAttribute("aria-pressed")).toBe("false");
  });

  it("keeps a toggle's name fixed and reads pan as a side, not a number", () => {
    render(
      <Timeline
        tracks={[{ ...TRACKS[0], muted: true, soloed: true, pan: -0.34 }]}
      />,
    );
    const mute = screen.getByTestId("timeline-lane-mute");
    expect(mute.getAttribute("aria-label")).toBe("Mute host");
    expect(mute.getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("timeline-lane-solo").getAttribute("aria-label")).toBe("Solo host");
    expect(screen.getByTestId("timeline-lane-pan").getAttribute("aria-valuetext")).toBe("L34");
  });
});
