/**
 * The browser's transport speaks ADR 0013 §2's wire (§9 row 6).
 *
 * A fake `fetch` stands in for the server and a fake `EventSource` for the
 * event stream, so each test can answer a command or push a frame when it
 * likes. What the app relies on, and so what this holds: a failed command
 * rejects with the bare error string, a slow command's 202 resolves when
 * its `job://done` arrives, an `Unlisten` stops the handler, and the open
 * project rides along on every request.
 */

import { afterEach, describe, expect, it, vi } from "vitest";

import { failureToShow, type ServerNotice } from "../lib/serverNotices";
import {
  STREAM_CHECK_FIRST_MS,
  STREAM_CHECK_MOST_MS,
  STREAM_HEALTHY_MS,
  WRITE_DROPPED,
  WRITE_GAVE_UP,
  DOWNLOAD_PROJECT_CHANGED,
  createHttpTransport,
  createServerSession,
} from "../lib/transport/http";
import { transportKindOf } from "../lib/transport";

interface Call {
  url: string;
  init: RequestInit;
}

/** One `EventSource`, recording its URL and listeners; `emit` pushes a frame. */
class FakeEventSource {
  static instances: FakeEventSource[] = [];
  listeners = new Map<string, Set<(e: MessageEvent) => void>>();
  closed = false;
  readyState = 0;
  constructor(
    public url: string,
    public init?: EventSourceInit,
  ) {
    FakeEventSource.instances.push(this);
  }
  addEventListener(name: string, listener: (e: MessageEvent) => void) {
    const set = this.listeners.get(name) ?? new Set();
    set.add(listener);
    this.listeners.set(name, set);
  }
  removeEventListener(name: string, listener: (e: MessageEvent) => void) {
    this.listeners.get(name)?.delete(listener);
  }
  close() {
    this.closed = true;
  }
  /** The browser's `error`: still retrying by itself, or given up (`CLOSED`, 2). */
  fail(gaveUp: boolean) {
    this.readyState = gaveUp ? 2 : 0;
    for (const l of [...(this.listeners.get("error") ?? [])]) l({} as MessageEvent);
  }
  emit(name: string, payload: unknown) {
    const data = JSON.stringify(payload);
    for (const l of [...(this.listeners.get(name) ?? [])]) l({ data } as MessageEvent);
  }
}

function json(status: number, body: unknown): Response {
  return new Response(body === undefined ? "" : JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

/** A transport over a fake server whose answers are `answer(call)`. */
function setup(
  answer: (call: Call) => Response | Promise<Response> = () => json(200, null),
  sleep: (ms: number) => Promise<void> = () => Promise.resolve(),
  random = 0.25,
) {
  FakeEventSource.instances = [];
  const notices: ServerNotice[] = [];
  /** How many commands were answered (`onAnswered`). */
  const answered = { count: 0 };
  const calls: Call[] = [];
  const fetch = vi.fn((url: string | URL | Request, init?: RequestInit) => {
    const call = { url: String(url), init: init ?? {} };
    calls.push(call);
    return Promise.resolve(answer(call));
  });
  /** Each wait a refused read was made to take, in ms; the wait itself is instant. */
  const sleeps: number[] = [];
  /** The page's clock: it moves only when the transport waits. */
  let clock = 0;
  const transport = createHttpTransport({
    fetch: fetch as unknown as typeof globalThis.fetch,
    EventSource: FakeEventSource as unknown as typeof EventSource,
    document,
    onNotice: (n) => notices.push(n),
    onAnswered: () => {
      answered.count += 1;
    },
    sleep: (ms) => {
      sleeps.push(ms);
      clock += ms;
      return sleep(ms);
    },
    random: () => random,
    now: () => clock,
  });
  const stream = () => FakeEventSource.instances[FakeEventSource.instances.length - 1];
  return { transport, calls, stream, notices, sleeps, answered };
}

const header = (call: Call, name: string) => (call.init.headers as Record<string, string>)[name];

describe("invoke", () => {
  it("posts the args as JSON to the command's route and resolves with the result", async () => {
    const { transport, calls } = setup(() => json(200, { tracks: 2 }));
    await expect(transport.invoke("list_tracks", { headId: "n1" })).resolves.toEqual({ tracks: 2 });
    expect(calls[0].url).toBe("/api/cmd/list_tracks");
    expect(calls[0].init.method).toBe("POST");
    expect(JSON.parse(String(calls[0].init.body))).toEqual({ headId: "n1" });
    expect(header(calls[0], "Content-Type")).toBe("application/json");
  });

  it("sends an empty object when there are no args, and a unit result is null", async () => {
    const { transport, calls } = setup(() => new Response("", { status: 200 }));
    await expect(transport.invoke("stop_playback")).resolves.toBeNull();
    expect(calls[0].init.body).toBe("{}");
  });

  it("rejects with the bare error string, as a Tauri command does", async () => {
    const { transport } = setup(() => json(401, { error: "NO_SESSION" }));
    await expect(transport.invoke("get_session_head")).rejects.toBe("NO_SESSION");
  });

  it("rejects with the status when the body is not the server's error", async () => {
    const { transport } = setup(() => new Response("<html>Bad Gateway</html>", { status: 502 }));
    await expect(transport.invoke("x")).rejects.toBe("HTTP 502: <html>Bad Gateway</html>");
  });

  it("rejects with a string when the network fails", async () => {
    const { transport } = setup(() => Promise.reject(new TypeError("Failed to fetch")));
    await expect(transport.invoke("x")).rejects.toBe("Failed to fetch");
  });

  it("resolves a 202 when its job://done arrives, not before", async () => {
    const { transport, stream } = setup(() => json(202, { job: "j1" }));
    let settled = false;
    const result = transport.invoke("send_message", { text: "hi" }).finally(() => (settled = true));
    await vi.waitFor(() => expect(stream().listeners.get("job://done")?.size).toBe(1));
    await new Promise((r) => setTimeout(r, 0));
    expect(settled).toBe(false);

    stream().emit("job://done", { job: "other", result: "not mine" });
    stream().emit("job://done", { job: "j1", result: { reply: "done" } });
    await expect(result).resolves.toEqual({ reply: "done" });
  });

  it("rejects a 202 with the bare string when its job fails", async () => {
    const { transport, stream } = setup(() => json(202, { job: "j2" }));
    const result = transport.invoke("render_range", {});
    await new Promise((r) => setTimeout(r, 0));
    stream().emit("job://done", { job: "j2", error: "render busy" });
    await expect(result).rejects.toBe("render busy");
  });

  it("gives the daily-limit notice for a job the day's render time stopped partway", async () => {
    const { transport, stream, notices } = setup(() => json(202, { job: "j3" }));
    const result = transport.invoke("render_range", {});
    await new Promise((r) => setTimeout(r, 0));
    const error = "render limit reached for today: this render was stopped partway";
    stream().emit("job://done", { job: "j3", error, status: 429, limit: "render", resetsAt: "2026-12-24T00:00:00Z" });
    await expect(result).rejects.toBe(error);
    expect(notices).toEqual([{ kind: "dailyLimit", message: error, limit: "render", resetsAt: "2026-12-24T00:00:00Z" }]);
  });

  it("gives no notice for a job that failed on its own", async () => {
    const { transport, stream, notices } = setup(() => json(202, { job: "j4" }));
    const result = transport.invoke("render_range", {});
    await new Promise((r) => setTimeout(r, 0));
    stream().emit("job://done", { job: "j4", error: "could not render", status: 500 });
    await expect(result).rejects.toBe("could not render");
    expect(notices).toEqual([]);
  });

  it("resolves a 202 whose job://done arrived before the 202 did", async () => {
    let answer!: (r: Response) => void;
    const { transport, stream } = setup(() => new Promise<Response>((r) => (answer = r)));
    const result = transport.invoke("send_message", {});
    await vi.waitFor(() => expect(answer).toBeDefined());
    stream().emit("job://done", { job: "early", result: 7 });
    answer(json(202, { job: "early" }));
    await expect(result).resolves.toBe(7);
  });
});

/** A refusal with `Retry-After`, as the server's rate limit and audio budget answer. */
function refused(status: number, seconds: number, error = "too many requests; slow down and try again") {
  return new Response(JSON.stringify({ error }), { status, headers: { "Retry-After": String(seconds) } });
}

// A reload of many lanes empties the per-user bucket, and a busy server
// answers lane draws 503 for a few seconds: a read waits that out (#1349).
describe("a read the server turns away for a moment", () => {
  it("waits as it is asked, with a little spread, and resolves with no notice", async () => {
    const answers = [refused(429, 1), refused(503, 5, "busy"), json(200, { peaks: [] })];
    const { transport, calls, notices, sleeps } = setup(() => answers.shift() as Response);
    await expect(transport.invoke("get_graph", { track: 0 })).resolves.toEqual({ peaks: [] });
    expect(calls).toHaveLength(3);
    expect(sleeps).toEqual([1250, 5250]);
    expect(notices).toEqual([]);
  });

  it("fails on the third refusal with that answer's string and one notice", async () => {
    const { transport, calls, notices, sleeps } = setup(() => refused(429, 1));
    await expect(transport.invoke("list_tracks")).rejects.toBe("too many requests; slow down and try again");
    expect(calls).toHaveLength(3);
    expect(sleeps).toHaveLength(2);
    expect(notices).toEqual([
      { kind: "rate", message: "too many requests; slow down and try again", retryAfterSeconds: 1 },
    ]);
  });

  it("stops before its waits would pass 30 s in all", async () => {
    const { transport, calls, sleeps } = setup(() => refused(503, 20, "busy"));
    await expect(transport.invoke("get_graph")).rejects.toBe("busy");
    expect(calls).toHaveLength(2);
    expect(sleeps).toEqual([20250]);
  });

  it("fails at once on a long wait, a daily allowance or any other failure", async () => {
    const answers = [
      refused(503, 60, "the server is short of memory for audio right now; try again in a minute"),
      json(429, { error: "render limit reached for today", limit: "render" }),
      json(500, { error: "broken" }),
    ];
    const { transport, calls, sleeps } = setup(() => answers.shift() as Response);
    await expect(transport.invoke("get_lane_peaks")).rejects.toMatch(/short of memory/);
    await expect(transport.invoke("get_lane_peaks")).rejects.toBe("render limit reached for today");
    await expect(transport.invoke("read_skill")).rejects.toBe("broken");
    expect(calls).toHaveLength(3);
    expect(sleeps).toEqual([]);
  });

});

// A write the rate limit refused failed at once, and the person's edit was
// lost (#1373). The rate limit refuses before the command starts, so the
// write never ran and may go again, as long as it keeps its place: no later
// write may land before it, and none may be sent under another project or
// person.
describe("a write the rate limit turns away for a moment", () => {
  const sent = (calls: Call[]) =>
    calls.map((c) => `${c.url.split("/").pop()}:${String(c.init.body)}@${header(c, "X-Edytlab-Project") ?? "-"}`);

  it("waits as it is asked and goes again, once, with the caller none the wiser", async () => {
    const answers = [refused(429, 1), json(200, { ok: true })];
    const { transport, calls, sleeps, notices } = setup(() => answers.shift() as Response);
    await expect(transport.invoke("set_track_gain", { track: 0, gainDb: -3 })).resolves.toEqual({ ok: true });
    expect(calls).toHaveLength(2);
    expect(sleeps).toEqual([1250]);
    expect(notices).toEqual([]);
  });

  it("keeps its place: writes asked while it waits go after it, in the order asked", async () => {
    const wakes: (() => void)[] = [];
    let refuse = true;
    const { transport, calls } = setup(
      (c) => {
        if (refuse && c.url.endsWith("/set_track_gain")) {
          refuse = false;
          return refused(429, 2);
        }
        return json(200, null);
      },
      () => new Promise<void>((r) => wakes.push(r)),
    );
    const first = transport.invoke("set_track_gain", { gainDb: -3 });
    await vi.waitFor(() => expect(wakes).toHaveLength(1));
    const second = transport.invoke("set_track_mute", { muted: true });
    const third = transport.invoke("set_track_gain", { gainDb: -6 });
    await new Promise((r) => setTimeout(r, 0));
    // Nothing overtakes the refused write while it waits.
    expect(calls).toHaveLength(1);
    wakes.shift()?.();
    await Promise.all([first, second, third]);
    expect(sent(calls)).toEqual([
      'set_track_gain:{"gainDb":-3}@-',
      'set_track_gain:{"gainDb":-3}@-',
      'set_track_mute:{"muted":true}@-',
      'set_track_gain:{"gainDb":-6}@-',
    ]);
    // Once the queue is empty, a write goes at once again.
    await transport.invoke("set_track_gain", { gainDb: -9 });
    expect(wakes).toHaveLength(0);
  });

  it("is never sent again once a later write has been sent: that one may have landed", async () => {
    const answers: (() => void)[] = [];
    const { transport, calls } = setup(
      () =>
        new Promise<Response>((resolve) =>
          answers.push(() =>
            resolve(answers.length <= 2 ? refused(429, 1) : json(200, null)),
          ),
        ),
    );
    const first = transport.invoke("set_track_gain", { gainDb: -3 });
    const second = transport.invoke("set_track_gain", { gainDb: -6 });
    await vi.waitFor(() => expect(answers).toHaveLength(2));
    answers[0]();
    // The first was overtaken on the wire: it fails as it always did.
    await expect(first).rejects.toMatch(/too many/);
    // The second was the last sent, so it waits and goes again.
    answers[1]();
    await vi.waitFor(() => expect(answers).toHaveLength(3));
    expect(sent(calls)[2]).toBe('set_track_gain:{"gainDb":-6}@-');
    answers[2]();
    await expect(second).resolves.toBeNull();
    expect(sent(calls).filter((c) => c.includes("-3"))).toHaveLength(1);
  });

  it("is not sent again after any other refusal: a 503 may follow a command that ran", async () => {
    const answers = [
      refused(503, 1, "busy"),
      refused(429, 60),
      json(429, { error: "render limit reached for today", limit: "render" }),
    ];
    const { transport, calls, sleeps } = setup(() => answers.shift() as Response);
    await expect(transport.invoke("set_track_gain", { gainDb: -3 })).rejects.toBe("busy");
    await expect(transport.invoke("set_track_gain", { gainDb: -3 })).rejects.toMatch(/too many/);
    await expect(transport.invoke("render_range", {})).rejects.toBe("render limit reached for today");
    expect(calls).toHaveLength(3);
    expect(sleeps).toEqual([]);
  });

  // Security's probe of c346e57: a project switch or a sign-out while the
  // refused answer's body was still being let go cleared the hold, and the
  // edit went again under the next project or person.
  function slow429(release: (r: () => void) => void): Response {
    return {
      status: 429,
      ok: false,
      headers: new Headers({ "Retry-After": "1" }),
      body: { cancel: () => new Promise<void>((r) => release(r)) },
    } as unknown as Response;
  }

  it("is dropped when the project changes while its refusal is let go", async () => {
    let releaseCancel: (() => void) | null = null;
    let answerOpen: (() => void) | null = null;
    let refuseOnce = true;
    const { transport, calls } = setup((c) => {
      if (c.url.endsWith("/open_project")) {
        if (String(c.init.body).includes('"a"')) return json(200, null);
        return new Promise<Response>((r) => (answerOpen = () => r(json(200, null))));
      }
      if (refuseOnce && c.url.endsWith("/set_track_gain")) {
        refuseOnce = false;
        return slow429((r) => (releaseCancel = r));
      }
      return json(200, { ok: true });
    });
    await transport.invoke("open_project", { path: "a" });
    const open = transport.invoke("open_project", { path: "b" });
    const edit = transport.invoke("set_track_gain", { gainDb: -3 }).catch((e: unknown) => e);
    await vi.waitFor(() => expect(releaseCancel).not.toBeNull());
    (answerOpen as unknown as () => void)();
    await open;
    (releaseCancel as unknown as () => void)();
    await expect(edit).resolves.toBe(WRITE_DROPPED);
    expect(sent(calls)).toEqual([
      'open_project:{"path":"a"}@-',
      'open_project:{"path":"b"}@a',
      'set_track_gain:{"gainDb":-3}@a',
    ]);
  });

  it("is dropped when the person signs out while its refusal is let go", async () => {
    let releaseCancel: (() => void) | null = null;
    let refuseOnce = true;
    const { transport, calls } = setup((c) => {
      if (refuseOnce && c.url.endsWith("/set_track_gain")) {
        refuseOnce = false;
        return slow429((r) => (releaseCancel = r));
      }
      return json(200, { ok: true });
    });
    await transport.invoke("open_project", { path: "a" });
    const edit = transport.invoke("set_track_gain", { gainDb: -3 }).catch((e: unknown) => e);
    await vi.waitFor(() => expect(releaseCancel).not.toBeNull());
    transport.sessionEnded();
    (releaseCancel as unknown as () => void)();
    await expect(edit).resolves.toBe(WRITE_DROPPED);
    expect(sent(calls).filter((c) => c.startsWith("set_track_gain"))).toHaveLength(1);
  });

  it("is dropped when the stream's check finds the session ended while its refusal is let go", async () => {
    let releaseCancel: (() => void) | null = null;
    let refuseOnce = true;
    const { transport, calls, stream } = setup((c) => {
      if (c.url.endsWith("/api/account")) return json(401, { error: "sign in first" });
      if (refuseOnce && c.url.endsWith("/set_track_gain")) {
        refuseOnce = false;
        return slow429((r) => (releaseCancel = r));
      }
      return json(200, { ok: true });
    });
    await transport.invoke("open_project", { path: "a" });
    await transport.listen("marker-changed", vi.fn());
    const edit = transport.invoke("set_track_gain", { gainDb: -3 }).catch((e: unknown) => e);
    await vi.waitFor(() => expect(releaseCancel).not.toBeNull());
    stream().fail(true);
    await vi.waitFor(() => expect(calls.some((c) => c.url.endsWith("/api/account"))).toBe(true), {
      timeout: 5_000,
    });
    (releaseCancel as unknown as () => void)();
    await expect(edit).resolves.toBe(WRITE_DROPPED);
    expect(calls.filter((c) => c.url.endsWith("/set_track_gain"))).toHaveLength(1);
  });

  it("waits at most 45 s in all, then fails plainly without going", async () => {
    // Every edit is refused for 29 s: each one ahead in the queue adds its
    // hold to the wait of the ones behind it.
    const wakes: (() => void)[] = [];
    const { transport, calls } = setup(
      (c) => (c.url.endsWith("/set_track_gain") ? refused(429, 29) : json(200, null)),
      () => new Promise<void>((r) => wakes.push(r)),
    );
    const a = transport.invoke("set_track_gain", { gainDb: -1 }).catch((e: unknown) => e);
    await vi.waitFor(() => expect(wakes).toHaveLength(1));
    const later = [-2, -3, -4].map((gainDb) =>
      transport.invoke("set_track_gain", { gainDb }).catch((e: unknown) => e),
    );
    for (let i = 0; i < 50; i++) {
      wakes.shift()?.();
      await new Promise((r) => setTimeout(r, 0));
    }
    // The first two: refused twice, past the 30 s a refusal may be waited
    // out, so they fail with the server's own refusal.
    await expect(a).resolves.toMatch(/too many/);
    await expect(later[0]).resolves.toMatch(/too many/);
    // The third went once and then waited past 45 s; the fourth never went.
    await expect(later[1]).resolves.toBe(WRITE_GAVE_UP);
    await expect(later[2]).resolves.toBe(WRITE_GAVE_UP);
    expect(sent(calls)).toEqual([
      'set_track_gain:{"gainDb":-1}@-',
      'set_track_gain:{"gainDb":-1}@-',
      'set_track_gain:{"gainDb":-2}@-',
      'set_track_gain:{"gainDb":-2}@-',
      'set_track_gain:{"gainDb":-3}@-',
    ]);
  });

  it("still waiting when the project or the person changes, is dropped and never sent", async () => {
    const wakes: (() => void)[] = [];
    let refuse = true;
    const { transport, calls } = setup(
      (c) => {
        if (refuse && c.url.endsWith("/set_track_gain")) {
          refuse = false;
          return refused(429, 2);
        }
        return json(200, null);
      },
      () => new Promise<void>((r) => wakes.push(r)),
    );
    await transport.invoke("open_project", { path: "a" });
    const first = transport.invoke("set_track_gain", { gainDb: -3 }).catch((e: unknown) => e);
    await vi.waitFor(() => expect(wakes).toHaveLength(1));
    const queued = transport.invoke("set_track_mute", { muted: true }).catch((e: unknown) => e);
    transport.sessionEnded();
    await expect(first).resolves.toBe(WRITE_DROPPED);
    await expect(queued).resolves.toBe(WRITE_DROPPED);
    wakes.splice(0).forEach((w) => w());
    await new Promise((r) => setTimeout(r, 0));
    expect(sent(calls)).toEqual(['open_project:{"path":"a"}@-', 'set_track_gain:{"gainDb":-3}@a']);
    // The hold went with it: the next write goes at once.
    await transport.invoke("set_track_gain", { gainDb: -1 });
    expect(wakes).toHaveLength(0);
  });
});

// Opening a project asks for about two outlines per lane at once; the
// server queues four per person and refuses the rest (#1340). Scrolling
// through hundreds of lanes spent the person's allowance on outlines, and
// their own edit was refused (#1363).
describe("lane outlines", () => {
  const track = (c: Call) => (JSON.parse(String(c.init.body)) as { track: number }).track;

  it("go two at a time, newest ask first, while other commands do not wait", async () => {
    const held: { track: number; answer: () => void }[] = [];
    const { transport, calls } = setup((c) =>
      c.url.endsWith("/get_lane_peaks")
        ? new Promise<Response>((resolve) => held.push({ track: track(c), answer: () => resolve(json(200, null)) }))
        : json(200, []),
    );
    const draws = [0, 1, 2, 3, 4].map((t) => transport.invoke("get_lane_peaks", { track: t }));
    await vi.waitFor(() => expect(held).toHaveLength(2));
    await expect(transport.invoke("list_tracks")).resolves.toEqual([]);
    await new Promise((r) => setTimeout(r, 0));
    expect(held).toHaveLength(2);
    held[1].answer();
    await vi.waitFor(() => expect(held).toHaveLength(3));
    held[0].answer();
    held[2].answer();
    await vi.waitFor(() => expect(held).toHaveLength(5));
    held[3].answer();
    held[4].answer();
    await Promise.all(draws);
    // The first two go at once; each later place goes to the newest ask
    // waiting, where a scroll stopped.
    expect(calls.filter((c) => c.url.endsWith("/get_lane_peaks")).map(track)).toEqual([0, 1, 4, 3, 2]);
  });

  it("take at most 40 at once and then 2 a second, leaving the rest of the allowance", async () => {
    const { transport, calls, sleeps } = setup(() => json(200, null));
    await Promise.all(Array.from({ length: 50 }, (_, t) => transport.invoke("get_lane_peaks", { track: t })));
    expect(calls).toHaveLength(50);
    // 40 at once, then one every 500 ms of the page's clock.
    expect(sleeps).toEqual(Array.from({ length: 10 }, () => 500));
  });

  it("wait together while the server refuses, and the person's command still goes", async () => {
    let refusals = 1;
    /** Each outline sent, with how many waits the page had made by then. */
    const sent: [number, number][] = [];
    const env = setup((c) => {
      if (!c.url.endsWith("/get_lane_peaks")) return json(200, null);
      sent.push([track(c), env.sleeps.length]);
      if (track(c) === 0 && refusals > 0) {
        refusals -= 1;
        return refused(429, 2);
      }
      return json(200, null);
    });
    await Promise.all([0, 1, 2].map((t) => env.transport.invoke("get_lane_peaks", { track: t })));
    // Lane 0 was refused while 1 drew: every lane held 2.25 s, so 2 waited
    // through the hold as well, and 0 went again after it.
    expect(env.sleeps).toEqual([2250]);
    expect(sent.slice(0, 2)).toEqual([
      [0, 0],
      [1, 0],
    ]);
    expect(sent.slice(2).sort()).toEqual([
      [0, 1],
      [2, 1],
    ]);
    expect(env.notices).toEqual([]);
    await expect(env.transport.invoke("duplicate_track", { track: 0 })).resolves.toBeNull();
  });

  it("keep asking past three refusals, and give up after two minutes with the refusal", async () => {
    let answered = 0;
    const { transport } = setup(() => (++answered <= 5 ? refused(429, 5) : json(200, { ok: true })));
    // Five refusals in a row are waited out, and the lane draws.
    await expect(transport.invoke("get_lane_peaks", { track: 0 })).resolves.toEqual({ ok: true });

    const never = setup(() => refused(429, 10));
    await expect(never.transport.invoke("get_lane_peaks", { track: 0 })).rejects.toMatch(/too many/);
    const waited = never.sleeps.reduce((a, b) => a + b, 0);
    expect(waited).toBeLessThanOrEqual(120_000);
    expect(waited).toBeGreaterThan(100_000);
  });

  /** A page whose waits end only when `wake()` is called, with outlines counted by project. */
  function heldClock(answer?: (c: Call) => Response | undefined) {
    const wakes: (() => void)[] = [];
    const env = setup(
      (c) => answer?.(c) ?? json(200, null),
      () => new Promise<void>((r) => wakes.push(r)),
    );
    const outlines = () =>
      env.calls.filter((c) => c.url.endsWith("/get_lane_peaks")).map((c) => header(c, "X-Edytlab-Project"));
    const wakeAll = async () => {
      for (let i = 0; i < 200 && wakes.length > 0; i++) {
        wakes.shift()?.();
        await new Promise((r) => setTimeout(r, 0));
      }
    };
    return { ...env, outlines, wakeAll };
  }

  it("still waiting when the project changes, are dropped and never sent under the next one", async () => {
    const t = heldClock();
    await t.transport.invoke("open_project", { path: "a" });
    const draws = Array.from({ length: 50 }, (_, i) =>
      t.transport.invoke("get_lane_peaks", { track: i }).then(
        () => "drawn",
        (e: unknown) => (e as Error).name,
      ),
    );
    await vi.waitFor(() => expect(t.outlines()).toHaveLength(40));
    await t.transport.invoke("open_project", { path: "b" });
    await t.wakeAll();
    const results = await Promise.all(draws);
    expect(results.filter((r) => r === "drawn")).toHaveLength(40);
    expect(results.filter((r) => r === "AbortError")).toHaveLength(10);
    expect(new Set(t.outlines())).toEqual(new Set(["a"]));
  });

  it("are dropped on a sign-out or a 401, and the old session's hold does not carry over", async () => {
    let refuse = true;
    let signedOut = false;
    const t = heldClock((c) => {
      if (signedOut && c.url.endsWith("/list_markers")) return json(401, { error: "sign in again" });
      if (c.url.endsWith("/get_lane_peaks") && refuse) {
        refuse = false;
        return refused(429, 20);
      }
      return undefined;
    });
    await t.transport.invoke("open_project", { path: "a" });
    // The first outline is refused: every outline is held 20 s.
    const first = t.transport.invoke("get_lane_peaks", { track: 0 }).catch((e: unknown) => (e as Error).name);
    await vi.waitFor(() => expect(t.outlines()).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 0));
    t.transport.sessionEnded();
    await expect(first).resolves.toBe("AbortError");
    // The next person's first outline goes at once, with no wait.
    const sleepsBefore = t.sleeps.length;
    await expect(t.transport.invoke("get_lane_peaks", { track: 1 })).resolves.toBeNull();
    expect(t.sleeps).toHaveLength(sleepsBefore);

    // A 401 on any command does the same to outlines still waiting.
    const many = Array.from({ length: 45 }, (_, i) =>
      t.transport.invoke("get_lane_peaks", { track: 10 + i }).catch((e: unknown) => (e as Error).name),
    );
    await vi.waitFor(() => expect(t.outlines().length).toBeGreaterThan(2));
    signedOut = true;
    await expect(t.transport.invoke("list_markers")).rejects.toBe("sign in again");
    await t.wakeAll();
    const results = await Promise.all(many);
    expect(results).toContain("AbortError");
    const sentAfter401 = t.outlines().length;
    await t.wakeAll();
    expect(t.outlines()).toHaveLength(sentAfter401);
  });

  it("asked before an edit in a long scroll still all draw", async () => {
    const t = heldClock();
    await t.transport.invoke("open_project", { path: "a" });
    const draws = Array.from({ length: 50 }, (_, i) => t.transport.invoke("get_lane_peaks", { track: i }));
    await vi.waitFor(() => expect(t.outlines()).toHaveLength(40));
    await t.transport.invoke("duplicate_track", { track: 0 });
    await t.wakeAll();
    await expect(Promise.all(draws)).resolves.toHaveLength(50);
    expect(t.outlines()).toHaveLength(50);
  });

  it("fail at once on a long wait or a daily allowance", async () => {
    const answers = [
      refused(503, 60, "the server is short of memory for audio right now; try again in a minute"),
      json(429, { error: "render limit reached for today", limit: "render" }),
    ];
    const { transport, calls, sleeps } = setup(() => answers.shift() as Response);
    await expect(transport.invoke("get_lane_peaks", { track: 0 })).rejects.toMatch(/short of memory/);
    await expect(transport.invoke("get_lane_peaks", { track: 1 })).rejects.toBe("render limit reached for today");
    expect(calls).toHaveLength(2);
    expect(sleeps).toEqual([]);
  });
});

// At open, several parts of the page ask for the same thing at once, and
// each send spends the person's request allowance (#1349).
describe("the same read asked twice at once", () => {
  it("is sent once and both askers get its answer; a later ask goes again", async () => {
    let release = () => {};
    const { transport, calls } = setup((c) =>
      c.url.endsWith("/get_active_provider")
        ? new Promise<Response>((r) => (release = () => r(json(200, "anthropic"))))
        : json(200, [1]),
    );
    const a = transport.invoke("get_active_provider");
    const b = transport.invoke("get_active_provider");
    await vi.waitFor(() => expect(calls).toHaveLength(1));
    release();
    await expect(Promise.all([a, b])).resolves.toEqual(["anthropic", "anthropic"]);
    const lists = [transport.invoke<number[]>("list_markers"), transport.invoke<number[]>("list_markers")];
    const [first, second] = await Promise.all(lists);
    expect(first).toEqual(second);
    expect(first).not.toBe(second);
    const c = transport.invoke("get_active_provider");
    await vi.waitFor(() => expect(calls).toHaveLength(3));
    release();
    await expect(c).resolves.toBe("anthropic");
  });

  it("shares a failure too, and never shares across args, projects or writes", async () => {
    const { transport, calls } = setup((c) =>
      c.url.endsWith("/read_skill") ? json(404, { error: "no such skill" }) : json(200, null),
    );
    const failed = await Promise.all([
      transport.invoke("read_skill", { name: "a" }).catch((e: unknown) => e),
      transport.invoke("read_skill", { name: "a" }).catch((e: unknown) => e),
    ]);
    expect(failed).toEqual(["no such skill", "no such skill"]);
    expect(calls).toHaveLength(1);
    await Promise.all([
      transport.invoke("read_skill", { name: "b" }).catch(() => undefined),
      transport.invoke("save_view_state", { view: {} }),
      transport.invoke("save_view_state", { view: {} }),
    ]);
    expect(calls).toHaveLength(4);
    await transport.invoke("open_project", { path: "p2" });
    await Promise.all([transport.invoke("list_tracks"), transport.invoke("list_tracks")]);
    expect(calls).toHaveLength(6);
  });
});

describe("a shared read never spans a change", () => {
  /** A server that holds each `get_graph` until `release(n)` answers it with `n`. */
  function heldGraphs() {
    const pending: ((n: number) => void)[] = [];
    let held: ((r: Response) => void) | null = null;
    const env = setup((c) => {
      if (c.url.endsWith("/get_graph")) {
        return new Promise<Response>((r) =>
          pending.push((n) => r(json(200, { n }))),
        );
      }
      if (c.url.endsWith("/set_track_gain") && holdWrites) {
        return new Promise<Response>((r) => (held = r));
      }
      return json(200, null);
    });
    let holdWrites = false;
    const graphs = () =>
      env.calls.filter((c) => c.url.endsWith("/get_graph")).length;
    return {
      ...env,
      graphs,
      release: (i: number, n: number) => pending[i](n),
      holdWrites: () => (holdWrites = true),
      finishWrite: () => held?.(json(200, null)),
    };
  }

  it("a read asked after a write is sent goes again, so a refresh sees the edit", async () => {
    const t = heldGraphs();
    const before = t.transport.invoke("get_graph");
    await t.transport.invoke("set_track_gain", { track: 0, gain: 1 });
    const after = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(2));
    t.release(0, 1);
    t.release(1, 2);
    await expect(before).resolves.toEqual({ n: 1 });
    await expect(after).resolves.toEqual({ n: 2 });
  });

  it("a read sent while a write runs is not joined once the write has finished", async () => {
    const t = heldGraphs();
    t.holdWrites();
    const write = t.transport.invoke("set_track_gain", { track: 0, gain: 1 });
    const during = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(1));
    t.finishWrite();
    await write;
    const refresh = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(2));
    t.release(0, 1);
    t.release(1, 2);
    await expect(during).resolves.toEqual({ n: 1 });
    await expect(refresh).resolves.toEqual({ n: 2 });
  });

  it("a server event (an agent's edit in a chat turn) ends the sharing", async () => {
    const t = heldGraphs();
    await t.transport.listen("agent://node-created", () => {});
    const before = t.transport.invoke("get_graph");
    t.stream().emit("agent://node-created", { node_id: "n2" });
    const after = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(2));
    t.release(0, 1);
    t.release(1, 2);
    await expect(after).resolves.toEqual({ n: 2 });
    await before;
  });

  it("another project's read is never shared", async () => {
    const t = heldGraphs();
    await t.transport.invoke("open_project", { path: "p1" });
    const first = t.transport.invoke("get_graph");
    await t.transport.invoke("open_project", { path: "p2" });
    const second = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(2));
    t.release(0, 1);
    t.release(1, 2);
    await expect(second).resolves.toEqual({ n: 2 });
    await first;
  });

  it("a sign-in or sign-out ends the sharing, so the next person never gets the last one's answer", async () => {
    const t = heldGraphs();
    const first = t.transport.invoke("get_graph");
    t.transport.forgetSharedReads();
    const second = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(2));
    t.release(0, 1);
    t.release(1, 2);
    await expect(second).resolves.toEqual({ n: 2 });
    await first;
  });

  it("a sign-in or sign-out ends the sharing again once its request is answered, failed or not", async () => {
    const told: string[] = [];
    let answerSignIn = (_: Response) => {};
    const answers: (() => Response | Promise<Response>)[] = [
      () => new Promise<Response>((r) => (answerSignIn = r)),
      () => json(500, { error: "broken" }),
      () => json(200, null),
    ];
    const session = createServerSession({
      fetch: ((url: string) => {
        told.push(`sent ${url}`);
        return Promise.resolve((answers.shift() as () => Response | Promise<Response>)());
      }) as unknown as typeof globalThis.fetch,
      onSessionChange: () => told.push("changed"),
    });
    const signIn = session.start("token");
    await vi.waitFor(() => expect(told).toEqual(["changed", "sent /auth/session"]));
    answerSignIn(json(200, null));
    await signIn;
    expect(told).toEqual(["changed", "sent /auth/session", "changed"]);
    // The hourly renewal: told twice, and still one request.
    await expect(session.start("renewed")).rejects.toBe("broken");
    await session.end();
    expect(told).toEqual([
      "changed",
      "sent /auth/session",
      "changed",
      "changed",
      "sent /auth/session",
      "changed",
      "changed",
      "sent /api/sign-out",
      "changed",
    ]);
  });

  it("any answer of 401 ends the sharing: the server's session is gone", async () => {
    let signedOut = false;
    const pending: ((r: Response) => void)[] = [];
    const t = setup((c) => {
      if (c.url.endsWith("/get_graph")) return new Promise<Response>((r) => pending.push(r));
      return signedOut ? json(401, { error: "sign in again" }) : json(200, null);
    });
    const before = t.transport.invoke("get_graph");
    signedOut = true;
    await expect(t.transport.invoke("list_markers")).rejects.toBe("sign in again");
    const after = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.calls.filter((c) => c.url.endsWith("/get_graph"))).toHaveLength(2));
    pending.forEach((answer, i) => answer(json(200, { n: i })));
    await expect(after).resolves.toEqual({ n: 1 });
    await before;
  });

  it("an old read finishing late leaves the newer shared read in place", async () => {
    const t = heldGraphs();
    const old = t.transport.invoke("get_graph");
    t.transport.forgetSharedReads();
    const newer = t.transport.invoke("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(2));
    t.release(0, 1);
    await old;
    const joins = t.transport.invoke("get_graph");
    t.release(1, 2);
    await expect(Promise.all([newer, joins])).resolves.toEqual([
      { n: 2 },
      { n: 2 },
    ]);
    expect(t.graphs()).toBe(2);
  });

  it("every caller, the first too, gets its own copy", async () => {
    const t = heldGraphs();
    // The first asker changes its answer the moment it arrives, before
    // the second asker's copy is taken.
    const a = t.transport.invoke<{ n: number }>("get_graph").then((v) => {
      v.n = 99;
      return v;
    });
    const b = t.transport.invoke<{ n: number }>("get_graph");
    await vi.waitFor(() => expect(t.graphs()).toBe(1));
    t.release(0, 1);
    await expect(a).resolves.toEqual({ n: 99 });
    await expect(b).resolves.toEqual({ n: 1 });
  });
});

describe("the open project", () => {
  it("is sent with every request once open_project succeeds, and moves the stream", async () => {
    const { transport, calls, stream } = setup();
    await transport.invoke("list_recent_projects");
    expect(header(calls[0], "X-Edytlab-Project")).toBeUndefined();
    const first = stream();
    expect(first.url).toBe("/api/events?");

    const handler = vi.fn();
    await transport.listen("marker-changed", handler);
    await transport.invoke("open_project", { path: "p42" });
    await transport.invoke("list_tracks");
    expect(header(calls[2], "X-Edytlab-Project")).toBe("p42");

    expect(first.closed).toBe(true);
    expect(stream().url).toBe("/api/events?project=p42");
    expect(stream().init?.withCredentials).toBe(true);
    stream().emit("marker-changed", { id: 1 });
    expect(handler).toHaveBeenCalledWith({ payload: { id: 1 } });
  });

  it("is not changed by a failed open_project", async () => {
    const { transport, calls } = setup((c) =>
      c.url.endsWith("open_project") ? json(403, { error: "not yours" }) : json(200, null),
    );
    await expect(transport.invoke("open_project", { path: "theirs" })).rejects.toBe("not yours");
    await transport.invoke("list_tracks");
    expect(header(calls[1], "X-Edytlab-Project")).toBeUndefined();
  });

  it("follows save_project_as to its new project", async () => {
    const { transport, calls } = setup();
    await transport.invoke("save_project_as", { dest: "p7" });
    await transport.invoke("list_tracks");
    expect(header(calls[1], "X-Edytlab-Project")).toBe("p7");
  });

  it("names the project in file URLs, which answer Range (#1220)", async () => {
    const { transport } = setup();
    await expect(transport.mediaUrl("/data/u/1/p/a b.wav")).resolves.toBe("/api/file?p=%2Fdata%2Fu%2F1%2Fp%2Fa+b.wav");
    await transport.invoke("open_project", { path: "p1" });
    await expect(transport.mediaUrl("/x.wav")).resolves.toBe("/api/file?project=p1&p=%2Fx.wav");
  });
});

describe("listen", () => {
  it("shares one stream and hands each handler the JSON payload", async () => {
    const { transport, stream } = setup();
    const a = vi.fn();
    const b = vi.fn();
    await transport.listen("agent://text-delta", a);
    await transport.listen("tool-progress", b);
    expect(FakeEventSource.instances).toHaveLength(1);
    stream().emit("agent://text-delta", { text: "hi" });
    expect(a).toHaveBeenCalledWith({ payload: { text: "hi" } });
    expect(b).not.toHaveBeenCalled();
  });

  it("stops calling a handler once its Unlisten runs, and leaves the others", async () => {
    const { transport, stream } = setup();
    const a = vi.fn();
    const b = vi.fn();
    const stopA = await transport.listen("tool-progress", a);
    await transport.listen("tool-progress", b);
    stopA();
    stream().emit("tool-progress", 1);
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("drops the stream's listener for an event nobody listens to any more", async () => {
    const { transport, stream } = setup();
    const stop = await transport.listen("marker-changed", vi.fn());
    expect(stream().listeners.get("marker-changed")?.size).toBe(1);
    stop();
    stop();
    expect(stream().listeners.get("marker-changed")?.size).toBe(0);
  });
});

/**
 * A stream the browser gave up on (a 401 after a server restart, a proxy's
 * 502 while it restarts) is checked with a plain request, whose status the
 * page can read (#1352).
 */
describe("a stream the browser gave up on", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("reports signed out when the server answers 401, so the page recovers before anyone acts", async () => {
    vi.useFakeTimers();
    const { transport, stream, notices, calls } = setup((call) =>
      call.url.endsWith("/api/account") ? json(401, { error: "sign in first" }) : json(200, null),
    );
    await transport.listen("marker-changed", vi.fn());
    stream().fail(false);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls.filter((c) => c.url.endsWith("/api/account"))).toHaveLength(0);
    stream().fail(true);
    expect(stream().closed).toBe(true);
    await vi.advanceTimersByTimeAsync(STREAM_CHECK_FIRST_MS);
    expect(calls.filter((c) => c.url.endsWith("/api/account"))).toHaveLength(1);
    expect(notices).toEqual([{ kind: "signedOut" }]);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(calls.filter((c) => c.url.endsWith("/api/account"))).toHaveLength(1);
  });

  it("keeps asking, further apart, while the server is down or restarting, then opens the stream again", async () => {
    vi.useFakeTimers();
    const answers: (Response | Error)[] = [
      new Error("connection refused"),
      json(502, undefined),
      json(503, undefined),
      json(200, { status: "active" }),
    ];
    const at: number[] = [];
    const start = Date.now();
    const { transport, stream, notices } = setup((call) => {
      if (!call.url.endsWith("/api/account")) return json(200, null);
      at.push(Date.now() - start);
      const next = answers.shift()!;
      if (next instanceof Error) throw next;
      return next;
    }, undefined, 0.5);
    const handler = vi.fn();
    await transport.listen("marker-changed", handler);
    const first = stream();
    first.fail(true);
    await vi.advanceTimersByTimeAsync(STREAM_CHECK_FIRST_MS * 16);
    expect(at).toEqual([1_000, 3_000, 7_000, 15_000]);
    expect(notices).toEqual([]);
    expect(FakeEventSource.instances).toHaveLength(2);
    expect(stream()).not.toBe(first);
    stream().emit("marker-changed", { id: 1 });
    expect(handler).toHaveBeenCalledWith({ payload: { id: 1 } });
  });

  it("stops asking when the server is up but refuses the stream, and opens it again once a command answers", async () => {
    // A tab left idle: its workspace is evicted, so the stream answers 404
    // while the account answers 200. Asking again changes nothing.
    vi.useFakeTimers();
    const { transport, stream, calls } = setup((call) =>
      call.url.endsWith("/api/account") ? json(200, { status: "active" }) : json(200, null),
    );
    await transport.listen("marker-changed", vi.fn());
    stream().fail(true);
    // The account answers 200, so the stream is opened again: refused too.
    await vi.advanceTimersByTimeAsync(STREAM_CHECK_FIRST_MS * 2);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    stream().fail(true);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(calls.filter((c) => c.url.endsWith("/api/account"))).toHaveLength(1);
    expect(FakeEventSource.instances).toHaveLength(2);
    // The person acts: the command opens the workspace, then the stream opens.
    await transport.invoke("set_track_gain", { track: 0, db: -1 });
    expect(FakeEventSource.instances).toHaveLength(3);
    expect(stream().closed).toBe(false);
  });

  it("starts its waits from the first only after a reopened stream has stayed up", async () => {
    vi.useFakeTimers();
    const at: number[] = [];
    const start = Date.now();
    const { transport, stream } = setup(
      (call) => {
        if (!call.url.endsWith("/api/account")) return json(200, null);
        at.push(Date.now() - start);
        return at.length === 1 ? json(502, undefined) : json(200, { status: "active" });
      },
      undefined,
      0.5,
    );
    await transport.listen("marker-changed", vi.fn());
    stream().fail(true);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(at).toEqual([1_000, 3_000]);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    // Reopened, and up for long enough.
    stream().emit("open", null);
    await vi.advanceTimersByTimeAsync(STREAM_HEALTHY_MS);
    const ended = Date.now() - start;
    stream().fail(true);
    await vi.advanceTimersByTimeAsync(STREAM_CHECK_FIRST_MS);
    expect(at).toEqual([1_000, 3_000, ended + STREAM_CHECK_FIRST_MS]);
  });

  it("spreads its waits so a restarted server's tabs do not all ask at once, up to a most", async () => {
    vi.useFakeTimers();
    const firstAsk = async (random: number) => {
      const start = Date.now();
      let at = -1;
      const { transport, stream } = setup(
        (call) => {
          if (call.url.endsWith("/api/account") && at < 0) at = Date.now() - start;
          return call.url.endsWith("/api/account") ? json(502, undefined) : json(200, null);
        },
        undefined,
        random,
      );
      await transport.listen("marker-changed", vi.fn());
      stream().fail(true);
      await vi.advanceTimersByTimeAsync(2_000);
      return at;
    };
    expect(await firstAsk(0)).toBe(500);
    expect(await firstAsk(0.99)).toBe(1_490);
    // Down for long: never more than the most apart, spread included.
    const at: number[] = [];
    const start = Date.now();
    const { transport, stream } = setup((call) => {
      if (call.url.endsWith("/api/account")) at.push(Date.now() - start);
      return call.url.endsWith("/api/account") ? json(502, undefined) : json(200, null);
    }, undefined, 0.99);
    await transport.listen("marker-changed", vi.fn());
    stream().fail(true);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    const gaps = at.slice(1).map((t, i) => t - at[i]);
    expect(Math.max(...gaps)).toBe(STREAM_CHECK_MOST_MS);
  });
});

describe("dialogs, drops and downloads", () => {
  it("is not native, so confirmAction uses the browser's own dialog", () => {
    expect(setup().transport.isNative()).toBe(false);
  });

  it("refuses a folder picker: projects are picked in the page", async () => {
    await expect(setup().transport.openDialog({ directory: true })).rejects.toMatch(/projectPicker/);
  });

  it("uploads each chosen file and resolves with the staged paths", async () => {
    const { transport, calls } = setup((c) =>
      json(200, { path: `/staged/${decodeURIComponent(c.url.slice(c.url.lastIndexOf("/") + 1))}` }),
    );
    const files = [new File(["a"], "a.wav"), new File(["b"], "b b.mp3")];
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      expect(this.type).toBe("file");
      expect(this.multiple).toBe(true);
      expect(this.accept).toBe(".wav,.mp3");
      Object.defineProperty(this, "files", { value: files });
      this.dispatchEvent(new Event("change"));
    });
    const paths = await transport.openDialog({
      multiple: true,
      filters: [{ name: "Audio", extensions: ["wav", "mp3"] }],
    });
    click.mockRestore();
    expect(paths).toEqual(["/staged/a.wav", "/staged/b b.mp3"]);
    expect(calls.map((c) => [c.init.method, c.url])).toEqual([
      ["PUT", "/api/uploads/a.wav"],
      ["PUT", "/api/uploads/b%20b.mp3"],
    ]);
    expect(calls[0].init.body).toBe(files[0]);
  });

  // The server stores an upload under a name of its own, so the chosen
  // name is kept for the track (#1282).
  it("remembers each upload's chosen name for its staged path", async () => {
    let n = 0;
    const { transport } = setup(() => json(200, { path: `/staged/${(n += 1)}` }));
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      Object.defineProperty(this, "files", {
        value: [new File(["a"], "Lead vocal.wav"), new File(["b"], "drums.mp3")],
      });
      this.dispatchEvent(new Event("change"));
    });
    const paths = await transport.openDialog({ multiple: true });
    click.mockRestore();
    expect(paths).toEqual(["/staged/1", "/staged/2"]);
    expect(transport.originalNames(paths as string[])).toEqual(["Lead vocal.wav", "drums.mp3"]);
    // A list it did not hand over is named path by path.
    expect(transport.originalNames(["/staged/2", "/elsewhere/x.wav"])).toEqual(["drums.mp3", undefined]);
  });

  // The store keeps identical audio once, so identical files come back on
  // one path; each still keeps its own name (#1354).
  it("keeps each identical file's own name, for the list it handed over", async () => {
    const { transport } = setup(() => json(200, { path: "/staged/same" }));
    const pick = (names: string[]) => {
      const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
        this: HTMLInputElement,
      ) {
        Object.defineProperty(this, "files", { value: names.map((name) => new File(["x"], name)) });
        this.dispatchEvent(new Event("change"));
      });
      return transport.openDialog({ multiple: true }).finally(() => click.mockRestore());
    };
    const first = (await pick(["one.wav", "two.wav", "three.wav"])) as string[];
    const second = (await pick(["four.wav"])) as string[];
    expect(first).toEqual(["/staged/same", "/staged/same", "/staged/same"]);
    expect(transport.originalNames(first)).toEqual(["one.wav", "two.wav", "three.wav"]);
    expect(transport.originalNames(second)).toEqual(["four.wav"]);
  });

  it("resolves null when the picker is cancelled", async () => {
    const { transport } = setup();
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      this.dispatchEvent(new Event("cancel"));
    });
    await expect(transport.openDialog({ multiple: false })).resolves.toBeNull();
    click.mockRestore();
  });

  it("rejects with the server's string when an upload is refused", async () => {
    const { transport } = setup(() => json(413, { error: "too large" }));
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      Object.defineProperty(this, "files", { value: [new File(["a"], "a.wav")] });
      this.dispatchEvent(new Event("change"));
    });
    await expect(transport.openDialog({ multiple: false })).rejects.toBe("too large");
    click.mockRestore();
  });

  it("uploads dropped files and hands over the staged paths until unlistened", async () => {
    const { transport } = setup(() => json(200, { path: "/staged/x.wav" }));
    const handler = vi.fn();
    const stop = await transport.onFileDrop(handler);
    const drop = () => {
      const event = new Event("drop", { cancelable: true }) as DragEvent;
      Object.defineProperty(event, "dataTransfer", {
        value: { files: [new File(["x"], "x.wav")], types: ["Files"] },
      });
      document.dispatchEvent(event);
      return event;
    };
    expect(drop().defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(handler).toHaveBeenCalledWith(["/staged/x.wav"]));
    // The drop's own list carries the names, as the picker's does (#1354).
    expect(transport.originalNames(handler.mock.calls[0][0] as string[])).toEqual(["x.wav"]);
    stop();
    drop();
    await new Promise((r) => setTimeout(r, 0));
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("saves into the project's exports and downloads it on reveal", async () => {
    const { transport } = setup();
    await transport.invoke("open_project", { path: "p1" });
    const out = await transport.saveDialog({ defaultPath: "export.wav" });
    expect(out).toBe("exports/export.wav");

    const clicked: { href: string | null; download: string }[] = [];
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement,
    ) {
      clicked.push({ href: this.getAttribute("href"), download: this.download });
    });
    await transport.reveal(out ?? "");
    click.mockRestore();
    expect(clicked).toEqual([{ href: "/api/exports/export.wav?project=p1", download: "export.wav" }]);
  });
});

// The whole project as one ZIP (#1389). Where the browser can write a
// picked file the archive streams into it, so a refusal is said in words;
// elsewhere the browser's own download takes the route.
describe("downloadProject", () => {
  /** A picked file that records what was written to it and whether it was removed. */
  function pickedFile() {
    const written: Uint8Array[] = [];
    const file = {
      removed: false,
      aborted: false,
      written,
      createWritable: () =>
        Promise.resolve(
          new WritableStream<Uint8Array>({
            write: (chunk) => {
              written.push(chunk);
            },
            abort: () => {
              file.aborted = true;
            },
          }),
        ),
      remove: () => {
        file.removed = true;
        return Promise.resolve();
      },
    };
    return file;
  }

  function withPicker(pick: (options: { suggestedName: string }) => Promise<unknown>) {
    const win = window as unknown as { showSaveFilePicker?: unknown };
    win.showSaveFilePicker = vi.fn(pick);
    return () => {
      delete win.showSaveFilePicker;
    };
  }

  it("without a save picker, hands the route to the browser's download", async () => {
    const { transport, calls } = setup();
    const clicked: { href: string | null; download: string }[] = [];
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement,
    ) {
      clicked.push({ href: this.getAttribute("href"), download: this.download });
    });
    await expect(transport.downloadProject("p/Episode 12: a/b")).resolves.toBe("started");
    click.mockRestore();
    expect(clicked).toEqual([{ href: "/api/archive", download: "b.zip" }]);
    expect(calls).toEqual([]);
  });

  it("streams the archive into the picked file", async () => {
    const file = pickedFile();
    let offered = "";
    const restore = withPicker((o) => {
      offered = o.suggestedName;
      return Promise.resolve(file);
    });
    const { transport, calls } = setup(
      () => new Response(new Uint8Array([0x50, 0x4b, 3, 4]), { status: 200 }),
    );
    try {
      await expect(transport.downloadProject("Mix #2")).resolves.toBe("started");
    } finally {
      restore();
    }
    expect(offered).toBe("Mix _2.zip");
    expect(calls[0].url).toBe("/api/archive");
    expect(calls[0].init.method).toBe("GET");
    expect(calls[0].init.credentials).toBe("same-origin");
    expect(file.written.flatMap((c) => [...c])).toEqual([0x50, 0x4b, 3, 4]);
    expect(file.removed).toBe(false);
  });

  it("prepares after the picker and before the archive is asked for", async () => {
    const order: string[] = [];
    const file = pickedFile();
    const restore = withPicker(() => {
      order.push("picker");
      return Promise.resolve(file);
    });
    const { transport } = setup(() => {
      order.push("archive");
      return new Response(new Uint8Array([1]), { status: 200 });
    });
    try {
      await transport.downloadProject("p", () => {
        order.push("prepare");
        return Promise.resolve();
      });
    } finally {
      restore();
    }
    expect(order).toEqual(["picker", "prepare", "archive"]);
  });

  it("says the server's refusal in words and takes the empty file away", async () => {
    const file = pickedFile();
    const restore = withPicker(() => Promise.resolve(file));
    const { transport } = setup(() =>
      json(429, { error: "Today's download allowance is spent.", limit: "download" }),
    );
    try {
      await expect(transport.downloadProject("p")).rejects.toBe("Today's download allowance is spent.");
    } finally {
      restore();
    }
    expect(file.removed).toBe(true);
    expect(file.written).toEqual([]);
  });

  it("is cancelled, asking nothing of the server, when the picker is closed", async () => {
    const restore = withPicker(() => Promise.reject(new DOMException("closed", "AbortError")));
    const { transport, calls } = setup();
    try {
      await expect(transport.downloadProject("p")).resolves.toBe("cancelled");
    } finally {
      restore();
    }
    expect(calls).toEqual([]);
  });

  it("sends nothing when the project changed while the picker was open", async () => {
    const file = pickedFile();
    let release: (v: unknown) => void = () => undefined;
    const restore = withPicker(
      () =>
        new Promise((r) => {
          release = r;
        }),
    );
    const { transport, calls } = setup();
    await transport.invoke("open_project", { path: "p1" });
    try {
      const asked = transport.downloadProject("p1");
      await new Promise((r) => setTimeout(r, 0));
      await transport.invoke("open_project", { path: "p2" });
      release(file);
      await expect(asked).rejects.toBe(DOWNLOAD_PROJECT_CHANGED);
    } finally {
      restore();
    }
    expect(calls.filter((c) => c.url.includes("/api/archive"))).toEqual([]);
    expect(file.removed).toBe(true);
  });

  it("removes the empty file when the archive cannot be asked for", async () => {
    const file = pickedFile();
    const restore = withPicker(() => Promise.resolve(file));
    const { transport } = setup(() => Promise.reject(new TypeError("Failed to fetch")));
    try {
      await expect(transport.downloadProject("p")).rejects.toThrow("Failed to fetch");
    } finally {
      restore();
    }
    expect(file.removed).toBe(true);
    expect(file.written).toEqual([]);
  });

  it("aborts and removes the file when the archive stops part way", async () => {
    const file = pickedFile();
    const restore = withPicker(() => Promise.resolve(file));
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array([1, 2]));
        controller.error(new Error("connection reset"));
      },
    });
    const { transport } = setup(() => new Response(body, { status: 200 }));
    try {
      await expect(transport.downloadProject("p")).rejects.toBe(
        "The download stopped before the end: connection reset",
      );
    } finally {
      restore();
    }
    expect(file.aborted).toBe(true);
    expect(file.removed).toBe(true);
  });
});

// The server streams two uploads per person and refuses a third, so a
// batch of more files once loaded none of them (#1350).
describe("a batch of uploads", () => {
  /** Answers each upload when the test says, recording how many ran at once. */
  function heldUploads() {
    const held: { name: string; answer: () => void; refuse: (status: number, error: string) => void }[] = [];
    let running = 0;
    let most = 0;
    const env = setup(
      (c) =>
        new Promise<Response>((resolve) => {
          const name = decodeURIComponent(c.url.slice(c.url.lastIndexOf("/") + 1));
          running += 1;
          most = Math.max(most, running);
          const done = (r: Response) => {
            running -= 1;
            resolve(r);
          };
          held.push({
            name,
            answer: () => done(json(200, { path: `/staged/${name}` })),
            refuse: (status, error) => done(json(status, { error })),
          });
        }),
    );
    return { ...env, held, most: () => most };
  }

  function choose(files: File[]) {
    return vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      Object.defineProperty(this, "files", { value: files });
      this.dispatchEvent(new Event("change"));
    });
  }

  const wavs = (n: number) => Array.from({ length: n }, (_, i) => new File(["x"], `t${i + 1}.wav`));

  it("sends at most two at a time and hands the paths back in the order chosen", async () => {
    const { transport, held, most } = heldUploads();
    const click = choose(wavs(5));
    const paths = transport.openDialog({ multiple: true });
    await vi.waitFor(() => expect(held).toHaveLength(2));
    // Finished out of order: the second before the first.
    held[1].answer();
    await vi.waitFor(() => expect(held).toHaveLength(3));
    held[0].answer();
    await vi.waitFor(() => expect(held).toHaveLength(4));
    held[3].answer();
    await vi.waitFor(() => expect(held).toHaveLength(5));
    held[2].answer();
    held[4].answer();
    await expect(paths).resolves.toEqual([1, 2, 3, 4, 5].map((i) => `/staged/t${i}.wav`));
    click.mockRestore();
    expect(most()).toBe(2);
  });

  it("keeps a drop and a pick together to two at a time", async () => {
    const { transport, held, most } = heldUploads();
    const stop = await transport.onFileDrop(vi.fn());
    const event = new Event("drop", { cancelable: true }) as DragEvent;
    Object.defineProperty(event, "dataTransfer", { value: { files: wavs(2), types: ["Files"] } });
    document.dispatchEvent(event);
    const click = choose([new File(["y"], "picked.wav")]);
    const paths = transport.openDialog({ multiple: true });
    await vi.waitFor(() => expect(held).toHaveLength(2));
    await new Promise((r) => setTimeout(r, 0));
    expect(held).toHaveLength(2);
    held[0].answer();
    await vi.waitFor(() => expect(held).toHaveLength(3));
    held[1].answer();
    held[2].answer();
    await expect(paths).resolves.toEqual(["/staged/picked.wav"]);
    click.mockRestore();
    stop();
    expect(most()).toBe(2);
  });

  it("rejects with the first refusal and sends none of the files still waiting", async () => {
    const { transport, held } = heldUploads();
    const click = choose(wavs(4));
    const paths = transport.openDialog({ multiple: true });
    await vi.waitFor(() => expect(held).toHaveLength(2));
    held[0].refuse(413, "too large");
    await expect(paths).rejects.toBe("too large");
    held[1].answer();
    await new Promise((r) => setTimeout(r, 0));
    expect(held.map((h) => h.name)).toEqual(["t1.wav", "t2.wav"]);
    click.mockRestore();
  });

  it("tells the drop's caller why a drop was refused, instead of the console", async () => {
    const { transport } = setup(() => json(409, { error: "too many uploads at once; wait for one to finish" }));
    const handler = vi.fn();
    const onError = vi.fn();
    const stop = await transport.onFileDrop(handler, onError);
    const event = new Event("drop", { cancelable: true }) as DragEvent;
    Object.defineProperty(event, "dataTransfer", { value: { files: wavs(1), types: ["Files"] } });
    document.dispatchEvent(event);
    await vi.waitFor(() =>
      expect(onError).toHaveBeenCalledWith("too many uploads at once; wait for one to finish"),
    );
    expect(handler).not.toHaveBeenCalled();
    stop();
  });
});

// Security's probe of dc13770: work that waited across a project switch or
// a sign-out still went, under the old project or into the next person's
// session. Everything that waits before it sends checks one page ticket.
describe("work still waiting when the project or the person changes", () => {
  it("a refused read is dropped quietly, with no false reload notice", async () => {
    const wakes: (() => void)[] = [];
    let open = "a";
    let refuseOnce = true;
    const { transport, calls, notices } = setup(
      (c) => {
        const project = header(c, "X-Edytlab-Project");
        if (c.url.endsWith("/open_project")) {
          open = (JSON.parse(String(c.init.body)) as { path: string }).path;
          return json(200, null);
        }
        if (refuseOnce && c.url.endsWith("/list_tracks")) {
          refuseOnce = false;
          return refused(429, 1);
        }
        if (project && project !== open) return json(409, { error: "reload the page to carry on", reload: true });
        return json(200, []);
      },
      () => new Promise<void>((r) => wakes.push(r)),
    );
    await transport.invoke("open_project", { path: "a" });
    const read = transport.invoke("list_tracks").catch((e: unknown) => e);
    await vi.waitFor(() => expect(wakes).toHaveLength(1));
    await transport.invoke("open_project", { path: "b" });
    wakes.shift()?.();
    const dropped = await read;
    expect((dropped as DOMException).name).toBe("AbortError");
    // The page's own drop: a caller showing failures shows nothing for it.
    expect(failureToShow(dropped)).toBeNull();
    expect(calls.filter((c) => c.url.endsWith("/list_tracks"))).toHaveLength(1);
    expect(notices.filter((n) => n.kind !== "rate")).toEqual([]);
  });

  it("a dropped file waiting for an upload slot is not sent after a sign-out, and those on the wire are aborted", async () => {
    const answers: (() => void)[] = [];
    const signals: AbortSignal[] = [];
    const { transport, calls } = setup((c) => {
      if (!c.url.includes("/api/uploads/")) return json(200, null);
      signals.push(c.init.signal as AbortSignal);
      return new Promise<Response>((r) => answers.push(() => r(json(201, { path: "/staged/x.wav" }))));
    });
    const handler = vi.fn();
    const onError = vi.fn();
    const stop = await transport.onFileDrop(handler, onError);
    const event = new Event("drop", { cancelable: true }) as DragEvent;
    Object.defineProperty(event, "dataTransfer", {
      value: { files: [1, 2, 3].map((i) => new File(["x"], `f${i}.wav`)), types: ["Files"] },
    });
    document.dispatchEvent(event);
    await vi.waitFor(() => expect(answers).toHaveLength(2));
    transport.sessionEnded();
    // The two on the wire were told to stop.
    expect(signals.map((s) => s.aborted)).toEqual([true, true]);
    // A real fetch rejects once aborted; this one answers late, and its
    // answer is not taken either.
    answers.splice(0).forEach((a) => a());
    await vi.waitFor(() => expect(onError).toHaveBeenCalledWith(WRITE_DROPPED));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.filter((c) => c.url.includes("/api/uploads/"))).toHaveLength(2);
    expect(handler).not.toHaveBeenCalled();
    stop();
  });
});

describe("the build's choice of transport", () => {
  it("is Tauri unless the build asks for http, and refuses anything else", () => {
    expect(transportKindOf(undefined)).toBe("tauri");
    expect(transportKindOf("")).toBe("tauri");
    expect(transportKindOf("tauri")).toBe("tauri");
    expect(transportKindOf("http")).toBe("http");
    expect(() => transportKindOf("htpp")).toThrow(/VITE_EDYTLAB_TRANSPORT/);
  });
});

describe("page-wide notices", () => {
  it("still rejects with the bare string, and reports the failures that concern the page", async () => {
    const answers: Response[] = [
      json(401, { error: "sign in first" }),
      new Response(JSON.stringify({ error: "too many requests; slow down and try again" }), {
        status: 429,
        // Past the 30 s a refused write may wait, so it fails at once.
        headers: { "Retry-After": "45" },
      }),
      json(429, {
        error: "render limit reached for today",
        limit: "render",
        used: 7200,
        left: 0,
        budget: 7200,
        resetsAt: "2026-12-22T00:00:00Z",
      }),
      json(507, { error: "the server's storage is nearly full" }),
      json(409, { error: "reload the page to carry on", reload: true }),
      json(409, { error: "save a copy into a new, empty project" }),
      json(403, { error: "you are on the waitlist" }),
      json(400, { error: "bad id" }),
    ];
    const { transport, notices } = setup(() => answers.shift() as Response);
    const messages: unknown[] = [];
    for (let i = 0; i < 8; i++) messages.push(await transport.invoke("x").catch((e: unknown) => e));
    expect(messages).toEqual([
      "sign in first",
      "too many requests; slow down and try again",
      "render limit reached for today",
      "the server's storage is nearly full",
      "reload the page to carry on",
      "save a copy into a new, empty project",
      "you are on the waitlist",
      "bad id",
    ]);
    expect(notices).toEqual([
      { kind: "signedOut" },
      { kind: "rate", message: "too many requests; slow down and try again", retryAfterSeconds: 45 },
      {
        kind: "dailyLimit",
        message: "render limit reached for today",
        limit: "render",
        resetsAt: "2026-12-22T00:00:00Z",
      },
      { kind: "storageFull", message: "the server's storage is nearly full" },
      { kind: "reload", message: "reload the page to carry on" },
      { kind: "accountCheck" },
    ]);
  });

  // Person 21 on a full server saw a normal start screen while every boot
  // read failed (#1408): the full 503 now says so above the app, once per
  // refusal, and only the full one does.
  it("reports a full server, and not the other 503s", async () => {
    let calls = 0;
    const answers: Response[] = [
      new Response(JSON.stringify({ error: "the server is full; try again in a minute", full: true }), {
        status: 503,
        headers: { "Retry-After": "60" },
      }),
      new Response(JSON.stringify({ error: "the editor is busy" }), { status: 503 }),
    ];
    const { transport, notices } = setup(() => {
      calls += 1;
      return answers.shift() as Response;
    });
    await expect(transport.invoke("list_tracks")).rejects.toBe("the server is full; try again in a minute");
    // A wait past the 30 s a read may wait is not waited out.
    expect(calls).toBe(1);
    await expect(transport.invoke("x")).rejects.toBe("the editor is busy");
    expect(notices).toEqual([{ kind: "serverFull", retryAfterSeconds: 60 }]);
  });

  it("says when a command is answered, so a full notice can end, and not when it is refused", async () => {
    const answers: Response[] = [
      new Response(JSON.stringify({ error: "the server is full; try again in a minute", full: true }), {
        status: 503,
        headers: { "Retry-After": "60" },
      }),
      json(200, { tracks: 1 }),
    ];
    const { transport, answered } = setup(() => answers.shift() as Response);
    await expect(transport.invoke("list_tracks")).rejects.toBe("the server is full; try again in a minute");
    expect(answered.count).toBe(0);
    await expect(transport.invoke("list_tracks")).resolves.toEqual({ tracks: 1 });
    expect(answered.count).toBe(1);
  });

  it("does not count an answer to a command sent before the server said it was full", async () => {
    let answerEarly: (r: Response) => void = () => {};
    const early = new Promise<Response>((resolve) => {
      answerEarly = resolve;
    });
    const reads: Response[] = [
      new Response(JSON.stringify({ error: "the server is full; try again in a minute", full: true }), {
        status: 503,
        headers: { "Retry-After": "60" },
      }),
      json(200, null),
    ];
    const { transport, answered, calls } = setup((call) =>
      call.url.endsWith("/set_track_gain") ? early : (reads.shift() as Response),
    );
    const first = transport.invoke("set_track_gain", { track: 0, gainDb: -1 });
    await vi.waitFor(() => expect(calls.length).toBe(1));
    await expect(transport.invoke("list_tracks")).rejects.toBe("the server is full; try again in a minute");
    answerEarly(json(200, null));
    await first;
    expect(answered.count).toBe(0);
    await transport.invoke("list_tracks");
    expect(answered.count).toBe(1);
  });

  it("reports a full disk from an upload too", async () => {
    const { transport, notices } = setup(() => json(507, { error: "the server's storage is nearly full" }));
    const input = document.createElement("input");
    const create = vi.spyOn(document, "createElement").mockReturnValueOnce(input);
    const file = new File(["x"], "a.wav", { type: "audio/wav" });
    Object.defineProperty(input, "files", { value: [file] });
    vi.spyOn(input, "click").mockImplementation(() => input.dispatchEvent(new Event("change")));
    await expect(transport.openDialog({})).rejects.toBe("the server's storage is nearly full");
    expect(notices).toEqual([{ kind: "storageFull", message: "the server's storage is nearly full" }]);
    create.mockRestore();
  });
});
