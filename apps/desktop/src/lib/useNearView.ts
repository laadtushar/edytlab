import { useEffect, useState, type RefObject } from "react";

/**
 * Whether the element has come near its scroll box's view, and stayed there
 * a moment. Once true it stays true: what it gates (a lane's outline) is
 * fetched once and kept.
 *
 * A project of a few hundred tracks asked for every lane's outline at open,
 * more than the hosted server's per-person rate (240 a minute) allows, and
 * the lanes past it failed (#1363). Gated on this, a lane asks when it is
 * within `marginPx` of the view, so an open asks for the lanes on screen
 * and the next few, and a scroll asks for the lanes it reaches.
 *
 * `dwellMs` keeps a fast scroll through a long list from asking for every
 * lane it passes: a lane must stay near the view that long.
 *
 * `root` is the nearest ancestor carrying `rootAttribute`; with none, the
 * window's view. Where there is no IntersectionObserver (jsdom) the element
 * counts as near at once, which is how every lane behaved before.
 */
export function useNearView(
  ref: RefObject<Element | null>,
  { rootAttribute, marginPx, dwellMs }: { rootAttribute: string; marginPx: number; dwellMs: number },
): boolean {
  const [near, setNear] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const el = ref.current;
    if (near || !el) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const observer = new IntersectionObserver(
      (entries) => {
        const seen = entries.some((e) => e.isIntersecting);
        if (seen && timer === undefined) {
          timer = setTimeout(() => setNear(true), dwellMs);
        } else if (!seen && timer !== undefined) {
          clearTimeout(timer);
          timer = undefined;
        }
      },
      { root: el.parentElement?.closest(`[${rootAttribute}]`) ?? null, rootMargin: `${marginPx}px 0px` },
    );
    observer.observe(el);
    return () => {
      observer.disconnect();
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [ref, near, rootAttribute, marginPx, dwellMs]);
  return near;
}
