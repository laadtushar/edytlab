/**
 * Contrast, field edges and focus rings from the accessibility review
 * (#1456). jsdom draws nothing, so these pin the token each one uses.
 */

import { render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { TranscriptPane } from "../components/TranscriptPane";

const source = (path: string) => readFileSync(resolve(__dirname, "..", path), "utf8");

describe("focus rings (#1456)", () => {
  it("keeps an outline for forced colours to paint", () => {
    const css = source("styles.css");
    const rule = /\n:focus-visible \{[^}]*\}/.exec(css)![0];
    expect(rule).toContain("outline: 2px solid transparent");
    expect(rule).not.toContain("outline: none");
  });

  it("draws the ring inside the controls their containers clip", () => {
    render(
      <TranscriptPane
        words={[{ text: "hello", start_sec: 0, end_sec: 1, confidence: 0.2 }]}
        cutBlockedReason={null}
      />,
    );
    const pane = screen.getByTestId("transcript-pane");
    expect(pane.classList.contains("ring-inset")).toBe(true);
    expect(pane.style.outline).toBe("");
    expect(source("components/ClipStrip.tsx")).toContain('className="ring-inset"');
  });
});

describe("contrast (#1456)", () => {
  it("puts dark text on the accent and danger fills", () => {
    const gate = source("components/SignInGate.tsx");
    const filled = gate.match(/"[^"]*bg-\[var\(--(accent|danger)\)\][^"]*"/g)!;
    expect(filled).toHaveLength(4);
    for (const classes of filled) expect(classes).toContain("text-[var(--accent-fg)]");
  });

  it("edges text fields and graph lines with the 3:1 token", () => {
    expect(source("components/SignInGate.tsx").match(/className="field /g)).toHaveLength(2);
    expect(source("components/ProjectPickerModal.tsx")).toContain('className="field ');
    expect(source("components/GraphView.tsx")).toContain('EDGE_STROKE = "var(--border-input)"');
  });
});
