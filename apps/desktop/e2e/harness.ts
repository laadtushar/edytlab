/**
 * The real app, in a real browser, with only the Rust side replaced.
 *
 * Vitest runs components in jsdom, which has no layout, no Web Audio
 * and no shadow DOM that anything renders into — so a whole class of
 * bug cannot be seen there at all. WaveSurfer draws and scrolls inside
 * its own shadow root, and a component that sets `scrollLeft` on the
 * wrong element passes every jsdom test there is.
 *
 * So this page mounts the unmodified `src/main.tsx` in Chromium, from a
 * production build (see `vite.config.ts`), and replaces exactly one
 * thing: the IPC boundary to the backend, using Tauri's own
 * `@tauri-apps/api/mocks` rather than a hand-rolled stand-in.
 * Everything above that boundary — React, WaveSurfer, decoding, layout,
 * scrolling — is the code that ships.
 *
 * A test supplies the backend's answers before the page loads, as
 * `window.__E2E__.backend`, keyed by command name (see `backend.ts`).
 * Every call is recorded, and so is every command that had no answer:
 * a command the test did not anticipate is a fact about the app worth
 * seeing, not something to paper over with a default.
 */

import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";

import type { Backend } from "./backend";
import { FILE_ROUTE } from "./routes";

declare global {
  interface Window {
    __E2E__?: { backend: Backend };
    /** Every command the app called, with its arguments, in order. */
    __E2E_CALLS__: { cmd: string; args: unknown }[];
    __E2E_UNHANDLED__: string[];
    /** Settle a deferred answer, optionally as a rejection. */
    __E2E_DEFERRED__: Record<string, (value: unknown, rejected?: boolean) => void>;
    /** Raise a backend event, as the Rust side would. */
    __E2E_EMIT__: (event: string, payload?: unknown) => Promise<void>;
    __E2E_READY__: boolean;
    /** Work pending that could still call the backend (`e2e/fixtures.ts`). */
    __E2E_PENDING__?: () => number;
  }
}

const config = window.__E2E__ ?? { backend: {} };
window.__E2E_CALLS__ = [];
window.__E2E_UNHANDLED__ = [];
window.__E2E_DEFERRED__ = {};

// The app has mounted once its startup effects have run, and the two
// reads they make first have reached the backend: `list_tracks` (the
// timeline) and `get_session_head` (`useSessionHead`, whose effect
// registers its `agent://node-created` listener just before the read).
// Importing `main.tsx` only schedules React's first render, so a spec
// that raised an event or swapped the backend's answers right after the
// import could do it before the app listened or had asked anything (#1040).
// The listener itself needs no wait of its own: Tauri's `listen` records
// it in the same synchronous call that starts it, ahead of the read.
const BOOT_READS = ["list_tracks", "get_session_head"];
const pendingBootReads = new Set(BOOT_READS);
let bootReadsDone: () => void;
const bootReads = new Promise<void>((resolve) => {
  bootReadsDone = resolve;
});

mockWindows("main");
mockIPC(
  (cmd, args) => {
    window.__E2E_CALLS__.push({ cmd, args });
    // Resolved after this handler returns, so a deferred answer for the
    // call is already registered when a spec sees the app as ready.
    if (pendingBootReads.delete(cmd) && pendingBootReads.size === 0) bootReadsDone();
    if (Object.prototype.hasOwnProperty.call(config.backend, cmd)) {
      let answer = config.backend[cmd];
      // An answer that depends on one argument: the one for its value, and
      // a value the test did not list is a call it did not anticipate.
      if ("byArg" in answer) {
        const value = String((args as Record<string, unknown> | undefined)?.[answer.byArg]);
        if (!Object.prototype.hasOwnProperty.call(answer.answers, value)) {
          window.__E2E_UNHANDLED__.push(`${cmd} ${answer.byArg}=${value}`);
          return undefined;
        }
        answer = answer.answers[value];
      }
      // A string, not an `Error`. Every command returns
      // `CmdResult<T> = Result<T, String>`, so a failure reaches the
      // frontend as the bare message — and an error path tested
      // against an `Error` object is tested against a shape production
      // never produces.
      if ("reject" in answer) return Promise.reject(answer.reject);
      // Held until the test releases it, so a test can decide which of
      // two things the app hears first without sleeping and hoping.
      if ("deferred" in answer) {
        // One call per name: a second would replace the first resolver
        // and leave the first call hanging forever, unnoticed.
        if (answer.deferred in window.__E2E_DEFERRED__) {
          throw new Error(`deferred answer "${answer.deferred}" was called twice`);
        }
        return new Promise((resolve, reject) => {
          window.__E2E_DEFERRED__[answer.deferred] = (value, rejected) => {
            if (rejected) reject(value);
            else resolve(value);
          };
        });
      }
      // A copy, so a component that mutates what it was given cannot
      // change the answer the next caller gets.
      return structuredClone(answer.ok);
    }
    window.__E2E_UNHANDLED__.push(cmd);
    return undefined;
  },
  { shouldMockEvents: true },
);

// Tauri's asset protocol, served by `vite preview` instead. The backend
// hands the app an absolute path exactly as it would in production, and
// it is encoded the way Tauri's own `convertFileSrc` encodes it.
// `mockConvertFileSrc` is not used because it produces an
// `asset://localhost/` URL, which no browser outside Tauri can fetch.
(
  window as unknown as {
    __TAURI_INTERNALS__: { convertFileSrc: (path: string) => string };
  }
).__TAURI_INTERNALS__.convertFileSrc = (path) => FILE_ROUTE + encodeURIComponent(path);

window.__E2E_EMIT__ = (event, payload) => emit(event, payload);

await import("../src/main.tsx");
await bootReads;
window.__E2E_READY__ = true;
