/**
 * The `app` fixture: boot the real frontend against a stated backend.
 *
 * Two checks run after every test, once the app has gone quiet:
 *
 * - **No uncaught exception in the page.** An exception nothing asserted
 *   on is how a blank window ships — the first boot of this harness,
 *   given no answers, threw `Cannot read properties of undefined
 *   (reading 'length')` and rendered nothing at all.
 * - **No command the backend was not told how to answer.** A command a
 *   test did not anticipate is a fact about the app, not something a
 *   default should paper over.
 */

import { expect, test as base, type Page } from "@playwright/test";

import type { Backend } from "./backend";

/**
 * How long the app must go without calling the backend before a test
 * counts it as finished.
 *
 * It has to outlast the longest delay the app waits before calling the
 * backend, or a call still pending is missed. Those delays are the
 * selection-context debounce (250 ms), the Settings model catalogue
 * (400 ms) and view-state persistence (500 ms). The first version waited
 * 750 ms, which passed but left 250 ms of margin, so this waits three
 * times the longest of them.
 */
const QUIET_MS = 1_500;
/**
 * How long the app must go without calling the backend when it also has
 * nothing pending that could call it later: no timer or interval of up to
 * `QUIET_MS` scheduled, no animation frame requested, no fetch or audio
 * decode in flight (`watchPendingWork`). Long enough for an answer's
 * promise chain to make its follow-up call; the backend answers at once.
 */
const PENDING_FREE_QUIET_MS = 250;
const SETTLE_TIMEOUT_MS = 15_000;

export interface App {
  page: Page;
  /** Load the app with the backend answering as `backend` says. */
  boot(backend: Backend): Promise<void>;
  /**
   * Close the app and open it again, with the backend answering as
   * `backend` says from the start. The webview keeps nothing across it,
   * so what the test carries over (a saved path, the head the project
   * ended on) is what it passes in. Calls made before are forgotten:
   * `requestsFor` sees only the run that follows, as a window opened
   * afresh would.
   */
  restart(backend: Backend): Promise<void>;
  /** Raise a backend event, as the Rust side would. */
  emit(event: string, payload?: unknown): Promise<void>;
  /**
   * The arguments of every call the app made to `cmd`, in order. What
   * the app asks of the backend is its half of the IPC contract, and the
   * backend is the one boundary these tests fake.
   */
  requestsFor(cmd: string): Promise<unknown[]>;
  /**
   * Answer a call that was given a `deferred` answer, once the app has
   * made it. This is how a test fixes the order of two events instead of
   * racing them.
   */
  release(name: string, value: unknown): Promise<void>;
  /** Reject a held call with the backend's string error. */
  rejectDeferred(name: string, message: string): Promise<void>;
  /**
   * Wait until the app has stopped calling the backend (see `QUIET_MS`).
   * For asserting that something did *not* happen: a debounced call
   * that was going to be made has been made by then.
   */
  settle(): Promise<void>;
  /**
   * Change what the backend answers from now on — the state after an
   * edit, say. The mock reads its answers live, so the next call sees
   * these.
   */
  become(answers: Backend): Promise<void>;
}

/**
 * Wait until the app has stopped calling the backend.
 *
 * The unanswered-command check used to run at whatever moment a test
 * reached it, and it failed on one run and passed on the next: the
 * timeline calls `save_view_state` after a 500 ms debounce, and whether
 * that had happened yet was a race. Checking once the app is quiet (see
 * `QUIET_MS`) gives the same verdict every run.
 */
async function settle(page: Page): Promise<void> {
  const deadline = Date.now() + SETTLE_TIMEOUT_MS;
  let last = -1;
  let quietSince = Date.now();
  while (Date.now() < deadline) {
    const { calls, pending } = await page.evaluate(() => ({
      calls: window.__E2E_CALLS__.length,
      pending: window.__E2E_PENDING__?.() ?? Number.POSITIVE_INFINITY,
    }));
    const quiet = Date.now() - quietSince;
    if (calls !== last) {
      last = calls;
      quietSince = Date.now();
    } else if (quiet >= QUIET_MS || (pending === 0 && quiet >= PENDING_FREE_QUIET_MS)) {
      return;
    }
    await page.waitForTimeout(50);
  }
  throw new Error(`the app was still calling the backend after ${SETTLE_TIMEOUT_MS} ms`);
}

/**
 * Counts the work the page has pending that could still call the backend:
 * timers and intervals of up to `limit` ms, animation frames, fetches and
 * audio decodes. Installed before any page script runs, so the app's own
 * imports see the wrapped functions. A timer longer than `limit` is not
 * counted: the quiet window `settle` falls back to does not cover it either.
 */
function watchPendingWork(limit: number): void {
  const timers = new Set<unknown>();
  const frames = new Set<number>();
  let inFlight = 0;
  const w = window as unknown as Record<string, unknown> & typeof window;
  const { setTimeout: st, clearTimeout: ct, setInterval: si, clearInterval: ci } = window;
  const { requestAnimationFrame: raf, cancelAnimationFrame: caf } = window;
  w.setTimeout = ((fn: TimerHandler, ms?: number, ...rest: unknown[]) => {
    if (typeof fn !== "function" || (Number(ms) || 0) > limit) return st(fn, ms, ...rest);
    const id = st(
      (...a: unknown[]) => {
        timers.delete(id);
        (fn as (...b: unknown[]) => void)(...a);
      },
      ms,
      ...rest,
    ) as unknown as number;
    timers.add(id);
    return id;
  }) as typeof window.setTimeout;
  w.setInterval = ((fn: TimerHandler, ms?: number, ...rest: unknown[]) => {
    const id = si(fn, ms, ...rest);
    if ((Number(ms) || 0) <= limit) timers.add(id);
    return id;
  }) as typeof window.setInterval;
  // Timeout and interval ids share one pool, and either clear works on both.
  w.clearTimeout = ((id?: number) => {
    timers.delete(id);
    ct(id);
  }) as typeof window.clearTimeout;
  w.clearInterval = ((id?: number) => {
    timers.delete(id);
    ci(id);
  }) as typeof window.clearInterval;
  w.requestAnimationFrame = (cb: FrameRequestCallback) => {
    const id: number = raf((t) => {
      frames.delete(id);
      cb(t);
    });
    frames.add(id);
    return id;
  };
  w.cancelAnimationFrame = (id: number) => {
    frames.delete(id);
    caf(id);
  };
  const counted = <T>(p: Promise<T>): Promise<T> => {
    inFlight += 1;
    return p.finally(() => {
      inFlight -= 1;
    });
  };
  const fetch0 = window.fetch;
  w.fetch = ((...a: Parameters<typeof fetch>) => counted(fetch0(...a))) as typeof fetch;
  const decode0 = BaseAudioContext.prototype.decodeAudioData;
  BaseAudioContext.prototype.decodeAudioData = function (
    this: BaseAudioContext,
    ...a: Parameters<typeof decode0>
  ) {
    return counted(decode0.apply(this, a));
  } as typeof decode0;
  w.__E2E_PENDING__ = () => timers.size + frames.size + inFlight;
}

export const test = base.extend<{ app: App }>({
  app: async ({ page }, use) => {
    const pageErrors: string[] = [];
    page.on("pageerror", (err) => pageErrors.push(err.message));
    await page.addInitScript(watchPendingWork, QUIET_MS);
    // The harness page carries the CSP the app ships (#334). Recorded from
    // before any page script runs, so a violation during boot counts.
    await page.addInitScript(() => {
      const seen: string[] = [];
      (window as unknown as { __E2E_CSP__: string[] }).__E2E_CSP__ = seen;
      document.addEventListener("securitypolicyviolation", (e) => {
        seen.push(`${e.violatedDirective} ${e.blockedURI}`);
      });
    });
    let booted = false;
    // A deferred answer the test never releases leaves a call pending
    // for good, and the test passes anyway. Checked at teardown.
    const released = new Set<string>();

    const app: App = {
      page,
      async boot(backend) {
        await page.addInitScript((b) => {
          window.__E2E__ = { backend: b };
        }, backend);
        await page.goto("/e2e/harness.html");
        await page.waitForFunction(() => window.__E2E_READY__ === true);
        booted = true;
      },
      async restart(backend) {
        // Init scripts run in the order they were added, on every load of
        // the page, so this one's backend replaces the one `boot` set.
        await page.addInitScript((b) => {
          window.__E2E__ = { backend: b };
        }, backend);
        await page.reload();
        await page.waitForFunction(() => window.__E2E_READY__ === true);
      },
      requestsFor: (cmd) =>
        page.evaluate(
          (c) => window.__E2E_CALLS__.filter((call) => call.cmd === c).map((call) => call.args),
          cmd,
        ),
      settle: () => settle(page),
      async release(name, value) {
        await page.waitForFunction((n) => n in window.__E2E_DEFERRED__, name);
        await page.evaluate(([n, v]) => window.__E2E_DEFERRED__[n](v), [name, value] as const);
        released.add(name);
      },
      async rejectDeferred(name, message) {
        await page.waitForFunction((n) => n in window.__E2E_DEFERRED__, name);
        await page.evaluate(([n, m]) => window.__E2E_DEFERRED__[n](m, true), [name, message] as const);
        released.add(name);
      },
      emit: (event, payload) =>
        page.evaluate(([e, p]) => window.__E2E_EMIT__(e, p), [event, payload] as const),
      become: (answers) =>
        page.evaluate((a) => {
          Object.assign(window.__E2E__!.backend, a);
        }, answers),
    };

    await use(app);

    // Settle first, and only then check. Checking page errors before
    // waiting let an exception thrown during the wait go unrecorded,
    // which a review proved with a `throw` scheduled 300 ms after the
    // test body ended.
    if (booted) await settle(page);
    expect(pageErrors, "uncaught exceptions in the page").toEqual([]);
    if (booted) {
      const violations = await page.evaluate(
        () => (window as unknown as { __E2E_CSP__?: string[] }).__E2E_CSP__ ?? [],
      );
      expect(violations, "what the shipped Content Security Policy refused").toEqual([]);
    }
    if (booted) {
      const pending = (await page.evaluate(() => Object.keys(window.__E2E_DEFERRED__))).filter(
        (name) => !released.has(name),
      );
      expect(pending, "deferred answers the test never released").toEqual([]);
      const unhandled = await page.evaluate(() => [...new Set(window.__E2E_UNHANDLED__)]);
      expect(unhandled, "commands the app called that the backend was not told how to answer").toEqual([]);
    }
  },
});

export { expect };
