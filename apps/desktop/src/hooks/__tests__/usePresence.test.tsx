/**
 * `usePresence` reopened during its leave (#1306).
 *
 * In the browser suite (reduced motion: every exit animation lasts
 * 0.01ms) Cancel then Open project… straight away lost the picker, and
 * Open did nothing until a reload: the overlay unmounted while `open`
 * stayed true, so the next Open set the same state and nothing
 * re-rendered. These tests hold the hook to one rule: while `open` is
 * true, nothing that belonged to the earlier leave may unmount it.
 */
import { act, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { LEAVE_MS, usePresence } from "../usePresence";

function Overlay({ open }: { open: boolean }) {
  const { mounted, leaving, onAnimationEnd } = usePresence(open);
  if (!mounted) return null;
  return (
    <div data-testid="overlay" data-leaving={leaving} onAnimationEnd={onAnimationEnd}>
      overlay
    </div>
  );
}

/** A button pair, so each change is its own click, as in the browser. */
function Harness({ strict = false }: { strict?: boolean }) {
  const [open, setOpen] = useState(true);
  const body = (
    <>
      <button onClick={() => setOpen(false)}>close</button>
      <button onClick={() => setOpen(true)}>open</button>
      <Overlay open={open} />
    </>
  );
  return strict ? <StrictMode>{body}</StrictMode> : body;
}

const endAnimation = (name: string) => {
  // jsdom has no AnimationEvent, so React listens for the prefixed
  // `webkitAnimationEnd` there; a plain `animationend` (and so
  // `fireEvent.animationEnd`) never reaches the handler and every
  // assertion below would pass for nothing.
  const event = new Event("webkitAnimationEnd", { bubbles: true });
  Object.defineProperty(event, "animationName", { value: name });
  fireEvent(screen.getByTestId("overlay"), event);
};

describe("usePresence reopened during its leave (#1306)", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("ignores the earlier leave's animationend once reopened", () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("close"));
    expect(screen.getByTestId("overlay").dataset.leaving).toBe("true");
    fireEvent.click(screen.getByText("open"));
    expect(screen.getByTestId("overlay").dataset.leaving).toBe("false");
    // The exit animation finished before the reopen re-rendered, and
    // the browser delivers its animationend on the next frame.
    act(() => endAnimation("overlay-out"));
    expect(screen.queryByTestId("overlay")).not.toBeNull();
  });

  for (const strict of [false, true]) {
    it(`stays mounted after the leave's timer would have fired${strict ? " (StrictMode)" : ""}`, () => {
      render(<Harness strict={strict} />);
      fireEvent.click(screen.getByText("close"));
      fireEvent.click(screen.getByText("open"));
      act(() => { vi.advanceTimersByTime(LEAVE_MS * 3); });
      expect(screen.queryByTestId("overlay")).not.toBeNull();
    });
  }

  it("still unmounts after a close that is not reopened", () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("close"));
    act(() => { vi.advanceTimersByTime(LEAVE_MS * 3); });
    expect(screen.queryByTestId("overlay")).toBeNull();
  });

  it("still ends a real leave on its own animationend", () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("close"));
    act(() => endAnimation("overlay-out"));
    expect(screen.queryByTestId("overlay")).toBeNull();
  });

  it("can close and reopen again after a reopen", () => {
    render(<Harness />);
    for (let i = 0; i < 3; i++) {
      fireEvent.click(screen.getByText("close"));
      fireEvent.click(screen.getByText("open"));
    }
    fireEvent.click(screen.getByText("close"));
    act(() => { vi.advanceTimersByTime(LEAVE_MS * 3); });
    expect(screen.queryByTestId("overlay")).toBeNull();
    fireEvent.click(screen.getByText("open"));
    expect(screen.getByTestId("overlay").dataset.leaving).toBe("false");
  });
});
