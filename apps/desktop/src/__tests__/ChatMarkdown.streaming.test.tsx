/**
 * A streaming reply is parsed in stretches (#1458): the finished ones once,
 * the growing one per delta. What shows must be what the whole reply shows.
 */
import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { ChatMarkdown, settledCuts } from "../components/ChatMarkdown";

const PARA = "Raised the **gain** on track 1 by 3 dB, then added a *high-pass* at 80 Hz.\n\n";
const TABLE = "| Track | Gain |\n|---|---|\n| Vocals | -3 dB |\n| Drums | 0 dB |\n\n";
const FENCE = "```\nline one\n\nline two after a blank line\n```\n\n";
const LIST = "- first\n\n  still the first item\n- second\n\n";

describe("settledCuts", () => {
  it("cuts only at a blank line before a line in the first column", () => {
    const text = PARA.repeat(3);
    const cuts = settledCuts(text, 10);
    expect(cuts).toEqual([PARA.length, PARA.length * 2]);
    for (const at of cuts) {
      expect(text.slice(at - 2, at)).toBe("\n\n");
    }
  });

  it("never cuts inside a fenced block or before an indented line", () => {
    const text = FENCE + LIST + PARA;
    const cuts = settledCuts(text, 1);
    // Not before "- second" either: the line above it is not blank.
    expect(cuts).toEqual([FENCE.length, FENCE.length + LIST.length]);
  });

  it("keeps a cut where it is as the reply grows", () => {
    const text = (PARA + TABLE + FENCE + LIST).repeat(20);
    const whole = settledCuts(text);
    for (let n = 0; n <= text.length; n += 97) {
      const part = settledCuts(text.slice(0, n));
      expect(whole.slice(0, part.length)).toEqual(part);
    }
  });

  it("leaves a short reply in one piece", () => {
    expect(settledCuts(PARA.repeat(5))).toEqual([]);
  });
});

describe("a streaming reply in stretches", () => {
  it("shows what the finished reply shows", () => {
    const text = (PARA + TABLE + FENCE + PARA).repeat(30) + "The last words";
    const streaming = render(<div className="chat-md"><ChatMarkdown text={text} pending /></div>);
    expect(settledCuts(text).length).toBeGreaterThan(2);
    // One tree puts a "\n" text node between its blocks; separate trees
    // don't. Whitespace between block elements renders as nothing.
    const html = (el: HTMLElement) => el.innerHTML.replace(/>\s+</g, "><");
    const shown = html(streaming.container);
    streaming.unmount();
    const done = render(<div className="chat-md"><ChatMarkdown text={text} /></div>);
    // The finished reply has no caret; the streaming one ends with it.
    expect(shown.replace(/<span data-testid="caret"[^>]*><\/span>/, "")).toBe(html(done.container));
    expect(done.container.querySelectorAll("table")).toHaveLength(30);
  });
});
