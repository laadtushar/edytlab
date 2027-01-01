/**
 * A drag across the transcript follows the pointer in the pane and tells
 * the app its range once, when it ends (#1458). Each report re-renders the
 * app and the timeline, which an hour of words made trail the pointer.
 */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { TranscriptPane } from "../components/TranscriptPane";

const WORDS = Array.from({ length: 8 }, (_, i) => ({
  text: `w${i}`,
  start_sec: i,
  end_sec: i + 0.8,
  confidence: 0.9,
}));

const selected = () =>
  screen.getAllByTestId("transcript-word").filter((w) => w.dataset.selected === "true").length;

afterEach(cleanup);

describe("a drag across the transcript", () => {
  it("lights the words it crosses, and reports the range when it ends", () => {
    const onSelectRange = vi.fn();
    render(<TranscriptPane words={WORDS} onSelectRange={onSelectRange} />);
    const words = screen.getAllByTestId("transcript-word");

    fireEvent.mouseDown(words[1], { button: 0 });
    fireEvent.mouseEnter(words[2]);
    fireEvent.mouseEnter(words[3]);
    fireEvent.mouseEnter(words[4]);
    expect(selected()).toBe(4);
    expect(onSelectRange, "not while the pointer moves").not.toHaveBeenCalled();

    fireEvent.mouseUp(window);
    expect(onSelectRange).toHaveBeenCalledTimes(1);
    expect(onSelectRange).toHaveBeenCalledWith({ start: 1, end: 4.8 });
  });

  it("reports a click on one word as that word", () => {
    const onSelectRange = vi.fn();
    render(<TranscriptPane words={WORDS} onSelectRange={onSelectRange} />);
    const words = screen.getAllByTestId("transcript-word");

    fireEvent.mouseDown(words[5], { button: 0 });
    fireEvent.mouseUp(window);
    expect(onSelectRange).toHaveBeenCalledWith({ start: 5, end: 5.8 });
  });

  it("reports nothing for a mouseup that ended no drag", () => {
    const onSelectRange = vi.fn();
    render(<TranscriptPane words={WORDS} onSelectRange={onSelectRange} />);
    fireEvent.mouseUp(window);
    expect(onSelectRange).not.toHaveBeenCalled();
  });
});
