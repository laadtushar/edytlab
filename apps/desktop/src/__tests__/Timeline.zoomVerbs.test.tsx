/**
 * Zoom to selection and fit to window (#161).
 *
 * These are the two most-used zoom verbs on any timeline and neither
 * existed: zoom was ± and reset only, so getting to a selected region
 * meant zooming and then scrolling to find it by hand.
 *
 * The assertion that matters is the *scale*: zoom-to-selection has to
 * ask for the pixels-per-second that makes the selection exactly fill
 * the pane. A button that merely changed the zoom by some amount would
 * look like it worked.
 */

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";

const { setScroll } = vi.hoisted(() => ({ setScroll: vi.fn() }));

vi.mock("wavesurfer.js", async () => {
  const { wavesurferWith, onDecode } = await import("./wavesurferStub");
  return wavesurferWith(() => ({
    on: onDecode(),
    // A promise, as the real one returns: `undefined` here made the
    // lane's `.catch` throw, so every lane recorded a failed load and
    // never had audio to scroll.
    load: vi.fn(() => Promise.resolve()),
    getDuration: () => 60,
    getWrapper: () => document.createElement("div"),
    getScroll: () => 0,
    setScroll,
  }));
});

import { Timeline, type TimelineHandle } from "../components/Timeline";

const PANE_WIDTH = 600;

function pinWidth() {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    value: PANE_WIDTH,
  });
}

const TRACKS = [
  { index: 0, name: "voice", audioPath: "/tmp/voice.wav", muted: false },
];

describe("Timeline zoom verbs", () => {
  it("zooms so the selection exactly fills the pane", () => {
    pinWidth();
    const onZoomChange = vi.fn();
    const { rerender } = render(
      <Timeline
        tracks={TRACKS}
        selection={{ start: 10, end: 15 }}
        onZoomChange={onZoomChange}
      />,
    );

    fireEvent.click(screen.getByTestId("zoom-to-selection-btn"));

    // A 5-second selection across a 600 px pane is 120 px/sec. Anything
    // else frames a different region.
    expect(onZoomChange).toHaveBeenCalledWith(120);

    // And the lane is taken to it once the zoom lands: 10 s in, at
    // 120 px/s. The scale alone frames the first five seconds of the
    // file, which is what this verb did until the scroll went to
    // WaveSurfer — the element that actually scrolls. e2e/zoom.spec.ts
    // shows it on screen.
    rerender(
      <Timeline
        tracks={TRACKS}
        selection={{ start: 10, end: 15 }}
        zoom={120}
        onZoomChange={onZoomChange}
      />,
    );
    expect(setScroll).toHaveBeenLastCalledWith(1200);
  });

  it("does nothing without a selection, and says so by being disabled", () => {
    pinWidth();
    const onZoomChange = vi.fn();
    render(
      <Timeline tracks={TRACKS} selection={null} onZoomChange={onZoomChange} />,
    );

    const btn = screen.getByTestId("zoom-to-selection-btn");
    expect(btn).toBeDisabled();
    fireEvent.click(btn);
    expect(onZoomChange).not.toHaveBeenCalled();
  });

  it("fit to window asks for auto-fit", () => {
    pinWidth();
    const onZoomChange = vi.fn();
    render(
      <Timeline
        tracks={TRACKS}
        selection={{ start: 10, end: 15 }}
        onZoomChange={onZoomChange}
      />,
    );

    fireEvent.click(screen.getByTestId("fit-to-window-btn"));
    // Zero is the auto-fit sentinel the lanes already understand.
    expect(onZoomChange).toHaveBeenCalledWith(0);
  });

  /**
   * The keyboard path goes through the imperative handle, which is what
   * App's Ctrl+E / Ctrl+F call. Worth pinning separately: a handle that
   * silently lost a method would leave the shortcuts dead while the
   * buttons kept working.
   */
  it("exposes both verbs on the imperative handle", () => {
    pinWidth();
    const onZoomChange = vi.fn();
    const ref = createRef<TimelineHandle>();
    render(
      <Timeline
        ref={ref}
        tracks={TRACKS}
        selection={{ start: 0, end: 30 }}
        onZoomChange={onZoomChange}
      />,
    );

    ref.current?.zoomToSelection();
    expect(onZoomChange).toHaveBeenCalledWith(20);

    ref.current?.fitToWindow();
    expect(onZoomChange).toHaveBeenLastCalledWith(0);
  });

  /**
   * ± step from the density on screen, bounded by fit (#1453). A minute in
   * a 300 px pane fits at 5 px/s: − used to ask for 10 (a fixed floor),
   * which zooms in. The keys go through the handle and step the same way.
   */
  it("steps ± from fit the right way, by button and by the handle", async () => {
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 300 });
    const onZoomChange = vi.fn();
    const ref = createRef<TimelineHandle>();
    const minute = [
      {
        ...TRACKS[0],
        clips: [{ start_sec: 0, length_sec: 60, source_path: "/tmp/voice.wav", volume_envelope: [] }],
      },
    ];
    render(<Timeline ref={ref} tracks={minute} zoom={0} onZoomChange={onZoomChange} />);
    await waitFor(() => expect(screen.getByTestId("zoom-in-btn")).toBeTruthy());

    fireEvent.click(screen.getByTestId("zoom-in-btn"));
    expect(onZoomChange).toHaveBeenLastCalledWith(8);

    fireEvent.click(screen.getByTestId("zoom-out-btn"));
    expect(onZoomChange).toHaveBeenLastCalledWith(0);

    ref.current?.zoomBy(1);
    expect(onZoomChange).toHaveBeenLastCalledWith(8);
    ref.current?.zoomBy(-1);
    expect(onZoomChange).toHaveBeenLastCalledWith(0);
  });
});
