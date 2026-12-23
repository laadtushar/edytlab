/** Waiting for a quiet moment, whose session a token is, and a turn a restart cut off: the restart recovery (#1352, #1377). */
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  CUT_OFF_FAILED_WITHIN_MS,
  RELOADED_FOR_RESTART_AT,
  TURN_IN_FLIGHT,
  cutOffFor,
  personOf,
  rememberTurn,
  takeCutOffTurn,
  turnEnded,
  turnFailed,
  unsentText,
  waitForQuiet,
} from "../lib/restartRecovery";

afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("unsentText", () => {
  it("is text in a text box, or in the field being typed in", () => {
    document.body.innerHTML = `<textarea></textarea><input type="text" id="name" /><input type="range" value="5" />`;
    expect(unsentText(document)).toBe(false);
    const box = document.querySelector("textarea")!;
    box.value = "make it louder";
    expect(unsentText(document)).toBe(true);
    box.value = "";
    const name = document.getElementById("name") as HTMLInputElement;
    name.value = "Vocals";
    expect(unsentText(document)).toBe(false);
    name.focus();
    expect(unsentText(document)).toBe(true);
  });
});

describe("waitForQuiet", () => {
  function setup() {
    vi.useFakeTimers();
    let clock = 0;
    const now = () => clock;
    const then = vi.fn();
    const advance = (ms: number) => {
      clock += ms;
      vi.advanceTimersByTime(ms);
    };
    return { now, then, advance };
  }

  it("goes once nothing has happened for the quiet time", () => {
    const { now, then, advance } = setup();
    waitForQuiet(document, then, 1_500, now);
    advance(1_000);
    document.dispatchEvent(new KeyboardEvent("keydown"));
    advance(1_000);
    expect(then).not.toHaveBeenCalled();
    advance(1_000);
    expect(then).toHaveBeenCalledTimes(1);
    advance(5_000);
    expect(then).toHaveBeenCalledTimes(1);
  });

  it("waits out a drag and unsent text", () => {
    const { now, then, advance } = setup();
    document.body.innerHTML = `<textarea></textarea>`;
    waitForQuiet(document, then, 1_500, now);
    document.dispatchEvent(new Event("pointerdown"));
    advance(10_000);
    expect(then).not.toHaveBeenCalled();
    document.dispatchEvent(new Event("pointerup"));
    document.querySelector("textarea")!.value = "half a sentence";
    advance(10_000);
    expect(then).not.toHaveBeenCalled();
    document.querySelector("textarea")!.value = "";
    advance(2_000);
    expect(then).toHaveBeenCalledTimes(1);
  });

  it("stops when told to", () => {
    const { now, then, advance } = setup();
    const stop = waitForQuiet(document, then, 1_500, now);
    stop();
    advance(10_000);
    expect(then).not.toHaveBeenCalled();
  });
});

describe("personOf", () => {
  it("reads the token's subject, and nothing from a token it cannot read", () => {
    const part = (o: object) => btoa(JSON.stringify(o)).replace(/=+$/, "");
    expect(personOf(`${part({ alg: "ES256" })}.${part({ sub: "u-1" })}.sig`)).toBe("u-1");
    expect(personOf("not-a-token")).toBeNull();
    expect(personOf("a.%%%.c")).toBeNull();
  });
});

describe("a turn a restart cut off (#1377)", () => {
  const store = () => {
    const m = new Map<string, string>();
    return {
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => void m.set(k, v),
      removeItem: (k: string) => void m.delete(k),
    };
  };
  const ana = { person: "person-ana", project: "projects/tone" };

  it("gives back a turn still running when the page reloaded for a restart, once", () => {
    const s = store();
    rememberTurn(s, "trim the end", ana, 1_000);
    s.setItem(RELOADED_FOR_RESTART_AT, "4000");
    expect(takeCutOffTurn(s)).toEqual({ text: "trim the end", ...ana });
    expect(takeCutOffTurn(s)).toBeNull();
  });

  it("gives back a send that failed shortly before the reload, not one that failed long before", () => {
    const s = store();
    rememberTurn(s, "trim the end", ana, 1_000);
    turnFailed(s, 2_000);
    s.setItem(RELOADED_FOR_RESTART_AT, String(2_000 + CUT_OFF_FAILED_WITHIN_MS));
    expect(takeCutOffTurn(s)?.text).toBe("trim the end");

    rememberTurn(s, "trim the end", ana, 1_000);
    turnFailed(s, 2_000);
    s.setItem(RELOADED_FOR_RESTART_AT, String(2_001 + CUT_OFF_FAILED_WITHIN_MS));
    expect(takeCutOffTurn(s)).toBeNull();
  });

  it("gives nothing back for a turn that ended, a reload before the send, or no reload mark", () => {
    const s = store();
    rememberTurn(s, "a", ana, 1_000);
    turnEnded(s);
    s.setItem(RELOADED_FOR_RESTART_AT, "4000");
    expect(takeCutOffTurn(s)).toBeNull();

    rememberTurn(s, "b", ana, 5_000);
    expect(takeCutOffTurn(s)).toBeNull();

    const t = store();
    rememberTurn(t, "c", ana, 1_000);
    expect(takeCutOffTurn(t)).toBeNull();
    expect(takeCutOffTurn(undefined)).toBeNull();
  });

  it("treats a damaged record as nothing", () => {
    const s = store();
    s.setItem(TURN_IN_FLIGHT, "{not json");
    s.setItem(RELOADED_FOR_RESTART_AT, "4000");
    expect(takeCutOffTurn(s)).toBeNull();
    expect(s.getItem(TURN_IN_FLIGHT)).toBeNull();
  });

  it("hands the text only to the same person in the same project", () => {
    const turn = { text: "trim the end", ...ana };
    expect(cutOffFor(turn, ana)).toBe("trim the end");
    expect(cutOffFor(turn, { ...ana, person: "person-ben" })).toBeNull();
    expect(cutOffFor(turn, { ...ana, project: "projects/other" })).toBeNull();
    expect(cutOffFor({ ...turn, person: null }, { ...ana, person: null })).toBeNull();
    expect(cutOffFor({ ...turn, project: null }, { ...ana, project: null })).toBeNull();
  });
});
