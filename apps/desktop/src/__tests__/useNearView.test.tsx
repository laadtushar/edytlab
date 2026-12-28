/**
 * A lane asks for its outline only once it has come near the view and
 * stayed there a moment (#1363): a project of hundreds of tracks must not
 * ask for every lane at open.
 */

import { act, render } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useNearView } from "../lib/useNearView";

type Callback = (entries: { isIntersecting: boolean }[]) => void;
const observers: { callback: Callback; options: IntersectionObserverInit; observed: Element[]; gone: boolean }[] = [];

class FakeObserver {
  private readonly me: (typeof observers)[number];
  constructor(callback: Callback, options: IntersectionObserverInit) {
    this.me = { callback, options, observed: [], gone: false };
    observers.push(this.me);
  }
  observe(el: Element) {
    this.me.observed.push(el);
  }
  disconnect() {
    this.me.gone = true;
  }
}

function Probe({ onNear }: { onNear: (near: boolean) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  onNear(useNearView(ref, { rootAttribute: "data-box", marginPx: 600, dwellMs: 120 }));
  return <div ref={ref} />;
}

function mount() {
  const seen: boolean[] = [];
  render(
    <div data-box="">
      <Probe onNear={(near) => seen.push(near)} />
    </div>,
  );
  return { last: () => seen[seen.length - 1] };
}

describe("useNearView", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    observers.length = 0;
    vi.stubGlobal("IntersectionObserver", FakeObserver);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("watches against the marked scroll box, with the margin either side", () => {
    mount();
    expect(observers).toHaveLength(1);
    expect((observers[0].options.root as Element).hasAttribute("data-box")).toBe(true);
    expect(observers[0].options.rootMargin).toBe("600px 0px");
  });

  it("is not near until the element has stayed near the view for the dwell", () => {
    const { last } = mount();
    expect(last()).toBe(false);
    act(() => observers[0].callback([{ isIntersecting: true }]));
    act(() => vi.advanceTimersByTime(119));
    expect(last()).toBe(false);
    act(() => vi.advanceTimersByTime(1));
    expect(last()).toBe(true);
    // Once near it stays so, and stops watching.
    expect(observers[0].gone).toBe(true);
  });

  it("does not count an element a fast scroll only passed", () => {
    const { last } = mount();
    act(() => observers[0].callback([{ isIntersecting: true }]));
    act(() => vi.advanceTimersByTime(60));
    act(() => observers[0].callback([{ isIntersecting: false }]));
    act(() => vi.advanceTimersByTime(1_000));
    expect(last()).toBe(false);
  });

  it("counts as near at once where there is no IntersectionObserver", () => {
    vi.unstubAllGlobals();
    const real = globalThis.IntersectionObserver;
    // @ts-expect-error jsdom has none; make sure of it for this test.
    delete globalThis.IntersectionObserver;
    try {
      const { last } = mount();
      expect(last()).toBe(true);
    } finally {
      if (real) globalThis.IntersectionObserver = real;
    }
  });
});
