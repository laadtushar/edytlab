/**
 * The HTTP implementation of `Transport`, for the browser build that talks
 * to `edytlab-server` (ADR 0013 §2). The only module in the app that calls
 * `fetch` or opens an `EventSource`; `transportImports.test.ts` holds that.
 *
 * The wire, from the ADR:
 *
 * - `invoke` is `POST /api/cmd/:name` with the args as JSON and the open
 *   project in `X-Edytlab-Project`. A failure is `{"error": "<string>"}`
 *   and rejects with that bare string, as a Tauri command does, because the
 *   app and the e2e fake backend both rely on a plain `String` error.
 *   A command that runs past 5 s is answered `202 {"job": id}` and finishes
 *   on the event stream as `job://done`; the promise resolves or rejects
 *   then, so callers cannot tell the difference.
 * - `listen` shares one `EventSource` per page on `GET /api/events`. Event
 *   names are the Tauri ones; each frame's `data` is the JSON payload.
 * - `mediaUrl` is `GET /api/file`, which answers `Range` for WaveSurfer.
 * - The open dialog and file drops upload each file (`PUT /api/uploads/:name`)
 *   and hand over the staged paths the server answers with; `originalNames`
 *   gives back each file's name as chosen, for the track (#1282), by the
 *   list handed over, since identical files share one stored path (#1354). Picking a
 *   project folder is not a transport call on the web (`lib/projectPicker`).
 * - `saveDialog` names a file in the project's `exports/`, which the server
 *   resolves; `reveal` then downloads it from `GET /api/exports/:name`.
 * - A read the server turns away for a moment (429 or 503 with
 *   `Retry-After`) waits and is sent again, a few times, before it fails
 *   (#1349); uploads go at most `UPLOADS_AT_ONCE` at a time (#1350), and
 *   lane outlines `LANE_DRAWS_AT_ONCE` at a time (#1340), paced so they
 *   leave the person room in the server's allowance, and waiting together
 *   while it refuses (#1363). The same read
 *   asked again while the first is on its way shares its answer.
 *
 * The server side of this is ADR 0013 §9 rows 3 to 5 (`crates/web-server`). Where
 * the ADR leaves a shape open, this file picks one and the server must
 * match it: `job://done` carries `{job, result}` or `{job, error}`, an
 * upload answers `{path}`, and the project id is whatever `open_project`
 * (`path`) or `save_project_as` (`dest`) was last called with successfully,
 * since on the web those arguments are project ids (§7).
 */

import { droppedWork, noticeFor, serverNotices, type FailureBody, type ServerNotice } from "../serverNotices";
import type { FileFilter, OpenDialogOptions, Transport, TransportEvent, Unlisten } from "./index";

/** The pieces of the browser this transport uses, so tests can fake them. */
export interface HttpTransportEnv {
  fetch: typeof fetch;
  EventSource: new (url: string, init?: EventSourceInit) => EventSource;
  document: Document;
  /** Prefix for every route; "" for the page's own origin. */
  base?: string;
  /** Told of failures that concern the whole page (`lib/serverNotices`). */
  onNotice?: (notice: ServerNotice) => void;
  /** Told each time a command is answered: the server had a place for it (#1408). */
  onAnswered?: () => void;
  /** Waits `ms` before a refused read is sent again; tests answer at once. */
  sleep?: (ms: number) => Promise<void>;
  /** A number in [0, 1) for the spread of those waits; `Math.random` by default. */
  random?: () => number;
  /** The time in ms, for pacing lane outlines; `Date.now` by default. */
  now?: () => number;
}

/**
 * The wait before checking on a stream the browser gave up on, doubled each
 * time up to the most, and spread by up to half either way so that every tab
 * of a restarted server does not come back in the same moment.
 */
export const STREAM_CHECK_FIRST_MS = 1_000;
export const STREAM_CHECK_MOST_MS = 30_000;

/**
 * How long a stream must stay open before its waits start again from the
 * first. A stream the server refuses while the account answers (its
 * workspace evicted after idling, or past the streams a person may hold)
 * gives up at once after opening, and must not reset them.
 */
export const STREAM_HEALTHY_MS = 5_000;

/** What `job://done` carries: the 202's job id and the outcome. */
interface JobDone {
  job: string;
  result?: unknown;
  error?: string;
  /** The status the work would have answered with, sent with `error`. */
  status?: number;
  [field: string]: unknown;
}

interface Outcome {
  ok: boolean;
  value: unknown;
}

const JOB_DONE = "job://done";
/** `EventSource.CLOSED`, which jsdom has no class to read it from. */
const CLOSED = 2;
/** Outcomes that arrived before their 202 did; the server keeps one 10 minutes. */
const EARLY_OUTCOMES_KEPT = 64;

/**
 * How a read the server refused for a moment is tried again (#1349): at most
 * `READ_TRIES` sends in all, and never more than `READ_RETRY_BUDGET_MS` of
 * waiting between them. A refusal that asks for a longer wait (the audio
 * budget's 60 s) fails at once, as does one without `Retry-After` (a daily
 * allowance), so the person hears about it instead of watching a lane spin.
 */
const READ_TRIES = 3;
const READ_RETRY_BUDGET_MS = 30_000;
/**
 * Up to this much is added to each wait, so the reads refused together (a
 * reload's lane outlines) do not all come back in the same instant and
 * empty the server's bucket again.
 */
const READ_RETRY_SPREAD_MS = 1_000;

/**
 * Whether a command only reads, and so may be sent again. Only reads are:
 * a write sent again after a later write could land out of order. Either
 * refusal is made before the command runs (the rate limit in `cmd.rs`, the
 * audio budget when it reserves), so a read sent again is not run twice.
 */
function isRead(command: string): boolean {
  return /^(get|list|read)_/.test(command) || OTHER_READS.has(command);
}
const OTHER_READS = new Set([
  "has_api_key",
  "has_api_key_for",
  "default_base_url_for",
  "third_party_notices",
]);

/** The wait a refusal asks for, in ms, when it is one a read may wait out; otherwise `null`. */
function retryWaitOf(response: Response): number | null {
  if (response.status !== 429 && response.status !== 503) return null;
  const header = response.headers.get("Retry-After");
  if (header === null || !/^\d+$/.test(header.trim())) return null;
  return Number.parseInt(header, 10) * 1000;
}

/**
 * Uploads in flight at once from this page: the server streams at most
 * `MAX_UPLOADS_PER_USER` (2, `crates/web-server/src/limits.rs`) per person
 * and refuses the next, so a batch larger than that goes a pair at a time.
 */
export const UPLOADS_AT_ONCE = 2;

/**
 * Lane outlines (`get_lane_peaks`) in flight at once from this page. Opening
 * a project asks for about two per lane at once; on the server a draw that
 * misses the peaks cache waits for the shared edit slot, and past four
 * waiting per person the rest are refused 503 (#1340). Two at a time never
 * reaches that, so lanes fill in one after another instead of failing.
 */
export const LANE_DRAWS_AT_ONCE = 2;

/**
 * How fast this page sends lane outlines: `LANE_DRAWS_BURST` at once, then
 * `LANE_DRAWS_PER_SEC`. The server allows a person 120 commands at once and
 * then 4 a second (`crates/web-server/src/limits.rs`). Scrolling through
 * hundreds of lanes asked for one outline after another until the person's
 * own edit was refused (#1363); paced, the outlines never take more than a
 * third of the burst or half the rate, so the rest is always the person's.
 */
export const LANE_DRAWS_BURST = 40;
export const LANE_DRAWS_PER_SEC = 2;

/**
 * How long a lane outline keeps asking while the server refuses for a
 * moment, counted from its first refusal. Each refusal holds every lane
 * outline for the wait it names, so the lanes back off together instead of
 * each spending the allowance again; a lane that gave up after three tries
 * stayed on "too many requests" (#1363).
 */
const LANE_RETRY_BUDGET_MS = 120_000;

/**
 * A limit of `size` tasks running at once: the returned function runs its
 * `work` once a place is free, in the order asked.
 */
function pool(size: number): <T>(work: () => Promise<T>) => Promise<T> {
  let running = 0;
  const waiting: (() => void)[] = [];
  return async (work) => {
    if (running < size) running += 1;
    // A place handed over by a finished task is already counted.
    else await new Promise<void>((resolve) => waiting.push(resolve));
    try {
      return await work();
    } finally {
      const next = waiting.shift();
      if (next) next();
      else running -= 1;
    }
  };
}

/**
 * The pace and order of lane outlines: at most `atOnce` in flight, one
 * token each from a bucket of `burst` refilled at `perSec`, and the newest
 * ask first, so the lanes where a scroll stops draw before the ones it only
 * passed. `hold(ms)` stops every send for `ms` and empties the bucket: the
 * server has said this page is out of allowance.
 */
function lanePacer(opts: {
  atOnce: number;
  burst: number;
  perSec: number;
  now: () => number;
  sleep: (ms: number) => Promise<void>;
}) {
  let tokens = opts.burst;
  let refilledAt = opts.now();
  let holdUntil = 0;
  let running = 0;
  let pumping = false;
  /** Each waiting send, told whether it may go (`false`: dropped by `reset`). */
  const waiting: ((admitted: boolean) => void)[] = [];
  /** Ends the pump's current wait early; `reset` uses it. */
  let interrupt: (() => void) | null = null;
  function pause(ms: number): Promise<void> {
    let mine: (() => void) | null = null;
    return new Promise<void>((resolve) => {
      mine = resolve;
      interrupt = resolve;
      void opts.sleep(ms).then(resolve);
    }).finally(() => {
      if (interrupt === mine) interrupt = null;
    });
  }
  function refill() {
    const t = opts.now();
    tokens = Math.min(opts.burst, tokens + ((t - refilledAt) * opts.perSec) / 1000);
    refilledAt = t;
  }
  async function pump() {
    if (pumping) return;
    pumping = true;
    try {
      while (waiting.length > 0 && running < opts.atOnce) {
        const held = holdUntil - opts.now();
        if (held > 0) {
          await pause(held);
          continue;
        }
        refill();
        if (tokens < 1) {
          await pause(Math.ceil(((1 - tokens) * 1000) / opts.perSec));
          continue;
        }
        tokens -= 1;
        running += 1;
        (waiting.pop() as (admitted: boolean) => void)(true);
      }
    } finally {
      pumping = false;
    }
  }
  return {
    /**
     * Run one send once its turn and a token come, if `current()` still
     * holds then; otherwise reject with an `AbortError`, which a lane
     * ignores, and give back the place and the token.
     */
    async send<T>(work: () => Promise<T>, current: () => boolean): Promise<T> {
      const admitted = current() && (await new Promise<boolean>((resolve) => {
        waiting.push(resolve);
        void pump();
      }));
      if (!admitted || !current()) {
        if (admitted) {
          running -= 1;
          tokens = Math.min(opts.burst, tokens + 1);
          void pump();
        }
        throw droppedWork("the project or sign-in changed");
      }
      try {
        return await work();
      } finally {
        running -= 1;
        void pump();
      }
    },
    hold(ms: number) {
      holdUntil = Math.max(holdUntil, opts.now() + ms);
      refill();
      tokens = 0;
    },
    /**
     * The project or the person changed: drop every waiting send and the
     * hold, which were the old one's. The bucket stays: the page's own pace.
     */
    reset() {
      holdUntil = 0;
      for (const go of waiting.splice(0)) go(false);
      interrupt?.();
    },
  };
}

/**
 * Writes the server turned away for a moment (#1373). Only reads used to
 * wait and go again; a refused write failed at once, and the person's edit
 * was lost. A write may be sent again only if it never ran: the rate
 * limit's 429 is decided before the command starts (`cmd.rs` admit). Order
 * is the other risk: a later write must not land before an earlier one. So
 * while any write is held, every write after it queues too, by the order
 * they were asked in, and they go one at a time once the hold is over; when
 * the queue is empty, writes go at once again. A refused write that a later
 * one has already overtaken on the wire is not sent again: it fails as
 * before, because the later write may already have landed. `reset` drops
 * the queue (another project or person) and the hold.
 */
function writeGate(opts: { now: () => number; sleep: (ms: number) => Promise<void> }) {
  let holdUntil = 0;
  /** Whether writes queue: from a refusal until the queue is empty again. */
  let holding = false;
  /** Whether a write let out of the queue is still on its way. */
  let busy = false;
  let pumping = false;
  /** Moves on `reset`, so a write let out before it cannot free a later one's turn. */
  let epoch = 0;
  const queue: { seq: number; go: (turn: number | null) => void }[] = [];
  let interrupt: (() => void) | null = null;
  function pause(ms: number): Promise<void> {
    let mine: (() => void) | null = null;
    return new Promise<void>((resolve) => {
      mine = resolve;
      interrupt = resolve;
      void opts.sleep(ms).then(resolve);
    }).finally(() => {
      if (interrupt === mine) interrupt = null;
    });
  }
  async function pump() {
    if (pumping) return;
    pumping = true;
    try {
      while (queue.length > 0 && !busy) {
        const held = holdUntil - opts.now();
        if (held > 0) {
          await pause(held);
          continue;
        }
        busy = true;
        (queue.shift() as (typeof queue)[number]).go(epoch);
      }
    } finally {
      pumping = false;
    }
  }
  return {
    holding: () => holding,
    /** Wait for `seq`'s turn, for `leave`; `null` if `reset` dropped it. */
    enter(seq: number): Promise<number | null> {
      return new Promise<number | null>((go) => {
        const at = queue.findIndex((q) => q.seq > seq);
        queue.splice(at < 0 ? queue.length : at, 0, { seq, go });
        void pump();
      });
    },
    /** The write let out of the queue on `turn` has its answer. */
    leave(turn: number) {
      if (turn !== epoch) return;
      busy = false;
      if (queue.length === 0 && holdUntil <= opts.now()) holding = false;
      void pump();
    },
    hold(ms: number) {
      holding = true;
      holdUntil = Math.max(holdUntil, opts.now() + ms);
    },
    reset() {
      epoch += 1;
      holdUntil = 0;
      holding = false;
      busy = false;
      for (const q of queue.splice(0)) q.go(null);
      interrupt?.();
    },
  };
}

/** Why a write still waiting was not sent: the project or the person changed. */
export const WRITE_DROPPED =
  "the project or the sign-in changed before this change could be sent, so it was not made";

/** Why a read still waiting was not sent: the page left its project or session. */
const DROPPED_READ = "the project or the sign-in changed, so this read was not sent";

/** Why a write waited out its time in the queue: it was not made. */
export const WRITE_GAVE_UP =
  "the server was too busy to take this change in time, so it was not made; try it again";

/**
 * The longest a write may wait, from when it was asked to when it is sent
 * again: a write past it fails with `WRITE_GAVE_UP` instead of going.
 */
export const WRITE_WAIT_BUDGET_MS = 45_000;

/** The commands whose argument names the project the window moves to. */
const PROJECT_ARG: Record<string, string> = { open_project: "path", save_project_as: "dest" };

/** The last segment of a path, `/` or `\` separated. */
function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/** `accept` for a file input, from dialog filters. Empty means anything. */
function acceptOf(filters: FileFilter[] | undefined): string {
  return (filters ?? []).flatMap((f) => f.extensions.map((e) => `.${e}`)).join(",");
}

/** A failed response: the bare error string a Tauri command rejects with, and the JSON body. */
async function failureOf(response: Response): Promise<{ message: string; body: FailureBody }> {
  const text = await response.text();
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
      const body = parsed as Record<string, unknown>;
      if (typeof body.error === "string") return { message: body.error, body };
    }
  } catch {
    // Not JSON: a proxy's or the platform's page, not the server's answer.
  }
  return { message: `HTTP ${response.status}${text ? `: ${text.slice(0, 200)}` : ""}`, body: null };
}

/** The bare error string from a failed response, as a Tauri command rejects. */
async function errorOf(response: Response): Promise<string> {
  return (await failureOf(response)).message;
}

/** An exception's message, as the bare string a command rejects with. */
function messageOf(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** A `Transport` over `env`'s fetch and EventSource; `httpTransport` below uses the browser's. */
/**
 * The browser's transport, plus what the sign-in tells it: a person signing
 * in or out ends every read shared so far (`forgetSharedReads`).
 */
export interface HttpTransport extends Transport {
  /** No read sent before now is shared with a caller from now on. */
  forgetSharedReads(): void;
  /**
   * The server's session ended (sign-out): also drops the lane outlines
   * still waiting their turn, which belong to that session.
   */
  sessionEnded(): void;
  /** Always here in the browser. */
  downloadProject(name: string, prepare?: () => Promise<void>): Promise<"started" | "cancelled">;
}

export function createHttpTransport(env: HttpTransportEnv): HttpTransport {
  const base = env.base ?? "";
  const sleep = env.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  const random = env.random ?? Math.random;
  const now = env.now ?? Date.now;
  let project: string | null = null;

  /** Event name to the app's handlers. `job://done` is also read here. */
  const handlers = new Map<string, Set<(e: TransportEvent<unknown>) => void>>();
  let source: EventSource | null = null;
  /** The listener added to `source` for each event name, to remove it again. */
  const sourceListeners = new Map<string, (e: MessageEvent) => void>();

  const pendingJobs = new Map<string, (o: Outcome) => void>();
  /** Each command send's number, in the order they leave the page. */
  let sends = 0;
  /**
   * The latest send the server refused 503 (full or busy): an answer to a send
   * made before it says nothing about room now, since that command may have
   * been holding the place that made the server full (#1408).
   */
  let lastRefusedSend = -1;

  /** The error string to reject with; tells `onNotice` when the failure concerns the page. */
  async function rejectionOf(response: Response): Promise<string> {
    // The server's session ended: whatever was asked under it is not
    // shared with what is asked under the next one.
    if (response.status === 401) {
      forgetSharedReads();
      newPageScope();
    }
    const { message, body } = await failureOf(response);
    const notice = noticeFor(response.status, body, message, response.headers.get("Retry-After"));
    if (notice) env.onNotice?.(notice);
    return message;
  }
  const earlyOutcomes = new Map<string, Outcome>();

  function headers(extra: Record<string, string> = {}): Record<string, string> {
    return project === null ? extra : { ...extra, "X-Edytlab-Project": project };
  }

  function query(params: Record<string, string>): string {
    const all = project === null ? params : { project, ...params };
    return new URLSearchParams(all).toString();
  }

  function dispatch(name: string, data: string) {
    let payload: unknown;
    try {
      payload = JSON.parse(data);
    } catch {
      payload = data;
    }
    if (name === JOB_DONE) settleJob(payload as JobDone);
    for (const handler of [...(handlers.get(name) ?? [])]) handler({ payload });
  }

  function settleJob(done: JobDone) {
    const outcome: Outcome =
      typeof done.error === "string"
        ? { ok: false, value: done.error }
        : { ok: true, value: done.result ?? null };
    // A job that ended on a page-wide refusal (a render stopped partway when
    // the day's render time ran out: 429 with `limit`) gives the same notice
    // the direct answer gives, so its caller shows it once, not in red.
    if (typeof done.error === "string" && done.status === 429 && typeof done.limit === "string") {
      const notice = noticeFor(done.status, done, done.error, null);
      if (notice) env.onNotice?.(notice);
    }
    const waiter = pendingJobs.get(done.job);
    if (waiter) {
      pendingJobs.delete(done.job);
      waiter(outcome);
      return;
    }
    earlyOutcomes.set(done.job, outcome);
    if (earlyOutcomes.size > EARLY_OUTCOMES_KEPT) {
      earlyOutcomes.delete(earlyOutcomes.keys().next().value as string);
    }
  }

  function addSourceListener(name: string) {
    if (!source || sourceListeners.has(name)) return;
    const listener = (e: MessageEvent) => {
      // An event says something changed on the server, an agent's edit in
      // a chat turn included: a read sent before it may hold the old state.
      forgetSharedReads();
      dispatch(name, String(e.data));
    };
    sourceListeners.set(name, listener);
    source.addEventListener(name, listener);
  }

  function removeSourceListener(name: string) {
    const listener = sourceListeners.get(name);
    if (!source || !listener) return;
    source.removeEventListener(name, listener);
    sourceListeners.delete(name);
  }

  /** Open the page's one stream, for the current project, if it is not open and not parked. */
  function ensureSource() {
    if (source || parked) return;
    const opened = new env.EventSource(`${base}/api/events?${query({})}`, { withCredentials: true });
    source = opened;
    // Up for a while: the next time it ends, the waits start from the first.
    opened.addEventListener("open", () => {
      if (healthy !== null) clearTimeout(healthy);
      healthy = setTimeout(() => {
        healthy = null;
        if (source !== opened) return;
        streamChecks = 0;
        reopenedAfterCheck = false;
      }, STREAM_HEALTHY_MS);
    });
    // The browser retries a dropped stream by itself, but gives up for good
    // on an answer that is not the stream: a 401 once a restart has ended
    // the server's sessions, or a proxy's 502 while it restarts (#1352).
    opened.addEventListener("error", () => {
      if (source === opened && opened.readyState === CLOSED) streamGaveUp();
    });
    addSourceListener(JOB_DONE);
    for (const name of handlers.keys()) addSourceListener(name);
  }

  let streamCheck: ReturnType<typeof setTimeout> | null = null;
  let streamChecks = 0;
  /** Set once a stream has been open for [`STREAM_HEALTHY_MS`]. */
  let healthy: ReturnType<typeof setTimeout> | null = null;
  /** The stream was opened again because the account answered 2xx, and has not stayed up since. */
  let reopenedAfterCheck = false;
  /**
   * The server is up and the person signed in, yet it refuses the stream:
   * no workspace open (evicted after idling) or too many streams. Asking
   * again changes nothing, so the page stops asking until a command
   * answers, which opens the workspace again, and then opens the stream.
   */
  let parked = false;

  function streamGaveUp() {
    source?.close();
    source = null;
    sourceListeners.clear();
    if (healthy !== null) clearTimeout(healthy);
    healthy = null;
    if (reopenedAfterCheck) {
      reopenedAfterCheck = false;
      parked = true;
      return;
    }
    scheduleStreamCheck();
  }

  function scheduleStreamCheck() {
    if (streamCheck !== null) return;
    const wait = Math.min(STREAM_CHECK_MOST_MS, STREAM_CHECK_FIRST_MS * 2 ** streamChecks * (0.5 + random()));
    streamChecks += 1;
    streamCheck = setTimeout(() => {
      streamCheck = null;
      void checkStream();
    }, wait);
  }

  /**
   * Asks the server, with a plain request whose status the page can read
   * (a stream's is hidden), why the stream ended. Signed out: the page-wide
   * notice, which the sign-in gate recovers from. Up: the stream again.
   * Down or restarting: ask again later.
   */
  async function checkStream() {
    if (source) return;
    let status: number | null = null;
    try {
      status = (await env.fetch(`${base}/api/account`, { method: "GET", credentials: "same-origin" })).status;
    } catch {
      status = null;
    }
    if (source) return;
    if (status === 401 || status === 403) {
      streamChecks = 0;
      if (status === 401) {
        // The session ended, as in `rejectionOf`: nothing asked under it
        // waits into the next one.
        forgetSharedReads();
        newPageScope();
      }
      env.onNotice?.(status === 401 ? { kind: "signedOut" } : { kind: "accountCheck" });
      return;
    }
    if (status !== null && status >= 200 && status < 300) {
      // The count is reset only once the stream stays up (`healthy`).
      reopenedAfterCheck = true;
      ensureSource();
      return;
    }
    scheduleStreamCheck();
  }

  /** The stream names its project; a new project needs a new stream. */
  function setProject(next: string) {
    if (next === project) return;
    project = next;
    forgetSharedReads();
    newPageScope();
    if (!source) return;
    source.close();
    source = null;
    sourceListeners.clear();
    ensureSource();
  }

  function waitForJob(job: string): Promise<Outcome> {
    const early = earlyOutcomes.get(job);
    if (early) {
      earlyOutcomes.delete(job);
      return Promise.resolve(early);
    }
    return new Promise((resolve) => pendingJobs.set(job, resolve));
  }

  /**
   * Each staged path's name on the person's machine, for `originalNames`: the
   * server stores an upload under a name of its own (#1282). One entry per
   * upload this page made, which a session keeps in the dozens. The store
   * keeps identical audio once, so two identical files share a path and this
   * holds the later name only (#1354): `namesByBatch` is what names a batch.
   */
  const originalNames = new Map<string, string>();
  /**
   * The chosen names, in order, of each list of paths `openDialog` or
   * `onFileDrop` handed over, keyed by that list itself: the one place where
   * identical files picked together still have their own names (#1354).
   * Weak, so a list the app has let go of takes its names with it.
   */
  const namesByBatch = new WeakMap<readonly string[], string[]>();

  /** Uploads share one pool: the server's cap is per person, not per batch. */
  const inUploadSlot = pool(UPLOADS_AT_ONCE);
  /**
   * Each read on its way, for askers to share, by the era it was sent in,
   * the project, the command and its args. A caller joins only a read sent
   * since the last change: a write sent or finished, a server event, an
   * upload, a project switched, a sign-in or sign-out
   * (`forgetSharedReads`). A new era is a new key, so a read of an old one
   * finishing late cannot remove a newer read's entry.
   */
  const readsInFlight = new Map<string, Promise<unknown>>();
  let readEra = 0;
  function forgetSharedReads() {
    readEra += 1;
    readsInFlight.clear();
  }
  /**
   * The project and the server session the page works in: bumped when
   * either changes (`setProject`, a sign-out, any 401). Work asked in one
   * scope never goes in the next: everything that waits before it sends
   * (a refused read, a lane outline, a held write, an upload waiting for a
   * slot) takes a `pageTicket` when it is asked and checks it before each
   * send. Uploads still on the wire are aborted with the scope's signal.
   */
  let pageScope = 0;
  let pageAbort = new AbortController();
  function newPageScope() {
    pageScope += 1;
    pageAbort.abort();
    pageAbort = new AbortController();
    lanes.reset();
    writes.reset();
  }
  /** The scope work was asked in: `current()` is false once the page moved on. */
  function pageTicket() {
    const asked = pageScope;
    return { current: () => pageScope === asked, signal: pageAbort.signal };
  }
  /** Refused writes wait in order; see `writeGate`. */
  const writes = writeGate({ now, sleep });
  /** The order writes were asked in, and the last of them sent. */
  let writeSeq = 0;
  let lastWriteSent = 0;

  /**
   * A write, sent at once unless writes are held. Only the rate limit's 429
   * is waited out: it refuses before the command starts (`cmd.rs` admit), so
   * the write never ran; a 503 can follow a command that did. Up to
   * `READ_TRIES` sends and `READ_RETRY_BUDGET_MS` of waiting, and never once
   * a later write has been sent. One still waiting when the project or the
   * person changes is not sent: it rejects with `WRITE_DROPPED`.
   */
  async function sendWrite(send: () => Promise<Response>): Promise<Response> {
    const seq = ++writeSeq;
    const ticket = pageTicket();
    const askedAt = now();
    let turn: number | null = null;
    /** The checks before a send again: the scope and the time. */
    const mayResend = () => {
      if (!ticket.current()) throw WRITE_DROPPED;
      if (now() - askedAt > WRITE_WAIT_BUDGET_MS) throw WRITE_GAVE_UP;
    };
    const enter = async () => {
      // Checked before the shortcut: a scope change clears the hold, so a
      // write that met it would otherwise find no queue and go at once.
      if (!ticket.current()) throw WRITE_DROPPED;
      if (!writes.holding()) return;
      turn = await writes.enter(seq);
      if (turn === null) throw WRITE_DROPPED;
      mayResend();
    };
    const go = () => {
      lastWriteSent = Math.max(lastWriteSent, seq);
      return send();
    };
    let firstRefused: number | null = null;
    try {
      await enter();
      for (let tries = 1; ; tries++) {
        const response = await go();
        const wait = response.status === 429 ? retryWaitOf(response) : null;
        if (wait === null || tries >= READ_TRIES || lastWriteSent > seq) return response;
        firstRefused ??= now();
        const spread = wait + Math.floor(random() * READ_RETRY_SPREAD_MS);
        if (now() + spread - firstRefused > READ_RETRY_BUDGET_MS) return response;
        writes.hold(spread);
        await response.body?.cancel();
        if (turn !== null) writes.leave(turn);
        turn = null;
        await enter();
        // Again right before the send: the page may have moved on, or a
        // later write gone, while this one waited.
        mayResend();
        if (lastWriteSent > seq) throw WRITE_GAVE_UP;
      }
    } finally {
      if (turn !== null) writes.leave(turn);
    }
  }

  /** Lane outlines are paced; see `LANE_DRAWS_AT_ONCE` and `LANE_DRAWS_BURST`. */
  const lanes = lanePacer({
    atOnce: LANE_DRAWS_AT_ONCE,
    burst: LANE_DRAWS_BURST,
    perSec: LANE_DRAWS_PER_SEC,
    now,
    sleep,
  });

  /**
   * A lane outline, sent at its pace and sent again while the server
   * refuses for a moment, for up to `LANE_RETRY_BUDGET_MS`; a refusal that
   * names a longer wait than `READ_RETRY_BUDGET_MS`, or none, is final.
   */
  async function sendLaneDraw(send: () => Promise<Response>): Promise<Response> {
    // An outline belongs to the project and session it was asked in; one
    // still waiting after either changed is dropped, not sent under the
    // next (an edit leaves it waiting: its lane still wants it).
    const { current } = pageTicket();
    let firstRefused: number | null = null;
    for (;;) {
      // Judged before the place is given up, so a hold starts before the
      // next outline can go.
      const { response, again } = await lanes.send(async () => {
        const response = await send();
        const asked = retryWaitOf(response);
        if (asked === null || asked > READ_RETRY_BUDGET_MS) return { response, again: false };
        firstRefused ??= now();
        const wait = asked + Math.floor(random() * READ_RETRY_SPREAD_MS);
        if (now() + wait - firstRefused > LANE_RETRY_BUDGET_MS) return { response, again: false };
        lanes.hold(wait);
        return { response, again: true };
      }, current);
      if (!again) return response;
      await response.body?.cancel();
    }
  }

  /**
   * Stage every file, `UPLOADS_AT_ONCE` at a time, and resolve with their
   * paths in the order given. The first refusal rejects the batch, and the
   * files still waiting are not sent.
   */
  async function uploadAll(files: File[]): Promise<string[]> {
    let failed = false;
    // The batch belongs to the scope it was dropped in: a file still waiting
    // for a slot after a sign-out or a project switch is not sent, so it
    // cannot land in the next person's staging area.
    const ticket = pageTicket();
    const sendHeaders = headers();
    const paths = await Promise.all(
      files.map((file) =>
        inUploadSlot(async () => {
          if (failed) return "";
          try {
            if (!ticket.current()) throw WRITE_DROPPED;
            return await upload(file, ticket, sendHeaders);
          } catch (e) {
            failed = true;
            throw e;
          }
        }),
      ),
    );
    namesByBatch.set(paths, files.map((file) => file.name));
    return paths;
  }

  /** Stage one file on the server; resolves with the path a command can take. */
  async function upload(
    file: File,
    ticket: ReturnType<typeof pageTicket>,
    sendHeaders: Record<string, string>,
  ): Promise<string> {
    // A stored upload is a change too (`forgetSharedReads`), on its way and once in.
    forgetSharedReads();
    let response: Response;
    try {
      response = await env.fetch(`${base}/api/uploads/${encodeURIComponent(file.name)}`, {
        method: "PUT",
        credentials: "same-origin",
        headers: { ...sendHeaders, "Content-Type": file.type || "application/octet-stream" },
        body: file,
        // Aborted on the wire when the scope changes: the server drops a
        // body cut short, so nothing is staged.
        signal: ticket.signal,
      });
    } catch (e) {
      if (!ticket.current()) throw WRITE_DROPPED;
      throw messageOf(e);
    }
    if (!ticket.current()) {
      await response.body?.cancel();
      throw WRITE_DROPPED;
    }
    if (!response.ok) throw await rejectionOf(response);
    const { path } = (await response.json()) as { path: string };
    originalNames.set(path, file.name);
    forgetSharedReads();
    return path;
  }

  /** A file input, clicked; `null` when the person cancels. */
  function chooseFiles(options: OpenDialogOptions): Promise<File[] | null> {
    return new Promise((resolve) => {
      const input = env.document.createElement("input");
      input.type = "file";
      input.multiple = options.multiple ?? false;
      const accept = acceptOf(options.filters);
      if (accept) input.accept = accept;
      input.addEventListener("change", () => resolve([...(input.files ?? [])]));
      // Fired when the picker closes with nothing chosen.
      input.addEventListener("cancel", () => resolve(null));
      input.click();
    });
  }

  /** One command, sent and answered; a refused read goes again (#1349). */
  async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    // Parked: the stream opens once this command has opened the workspace.
    ensureSource();
    // Every send of this call, a retry too, goes under the project it was
    // asked under, never one the page moved to while it waited.
    const sendHeaders = headers({ "Content-Type": "application/json" });
    const ticket = pageTicket();
    let sent = -1;
    const send = async (): Promise<Response> => {
      sent = sends++;
      try {
        return await env.fetch(`${base}/api/cmd/${encodeURIComponent(command)}`, {
          method: "POST",
          credentials: "same-origin",
          headers: sendHeaders,
          body: JSON.stringify(args ?? {}),
        });
      } catch (e) {
        throw messageOf(e);
      }
    };
    const laneDraw = command === "get_lane_peaks";
    let response = laneDraw
      ? await sendLaneDraw(send)
      : isRead(command)
        ? await send()
        : await sendWrite(send);
    // A refused read waits as the server asks and goes again (#1349);
    // only the last answer reaches the caller and the page's notices.
    for (let tries = 1, waited = 0; !laneDraw && tries < READ_TRIES && isRead(command); tries++) {
      const asked = retryWaitOf(response);
      if (asked === null) break;
      const wait = asked + Math.floor(random() * READ_RETRY_SPREAD_MS);
      if (waited + wait > READ_RETRY_BUDGET_MS) break;
      await response.body?.cancel();
      await sleep(wait);
      waited += wait;
      // A read of the project the page has left is dropped quietly, as a
      // lane outline is: sent under the old project it would only bring up
      // a false "reload the page" notice.
      if (!ticket.current()) throw droppedWork(DROPPED_READ);
      response = await send();
    }
    if (!response.ok) {
      if (response.status === 503) lastRefusedSend = Math.max(lastRefusedSend, sent);
      throw await rejectionOf(response);
    }
    // Answered, so the server had a place for it: a "server is full" notice
    // is out of date now (#1408), unless this was sent before the refusal.
    if (sent > lastRefusedSend) env.onAnswered?.();
    if (parked) {
      parked = false;
      ensureSource();
    }

    let result: unknown;
    if (response.status === 202) {
      const { job } = (await response.json()) as { job: string };
      const outcome = await waitForJob(job);
      if (!outcome.ok) throw outcome.value;
      result = outcome.value;
    } else {
      const text = await response.text();
      result = text === "" ? null : JSON.parse(text);
    }

    const projectArg = PROJECT_ARG[command];
    const next = projectArg ? args?.[projectArg] : undefined;
    if (typeof next === "string") setProject(next);
    return result as T;
  }

  return {
    forgetSharedReads,

    sessionEnded() {
      forgetSharedReads();
      newPageScope();
    },

    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      if (!isRead(command)) {
        // A write changes what a read answers, from when it is sent (a read
        // racing it may see either state) until it has finished.
        forgetSharedReads();
        const done = call<T>(command, args);
        done.then(forgetSharedReads, forgetSharedReads);
        return done;
      }
      // The same read already on its way is shared, not sent again: at
      // open, the chat, the settings and the plan button each ask for the
      // active provider at once, and every send spends the person's
      // request allowance (#1349). A read answers the same to each asker.
      const key = `${readEra}\n${project ?? ""}\n${command}\n${JSON.stringify(args ?? {})}`;
      // Each caller, the first too, gets its own copy, so one that changes
      // its answer does not change another's.
      const own = (v: unknown) => structuredClone(v) as T;
      const shared = readsInFlight.get(key);
      if (shared) return shared.then(own);
      const sent = call<T>(command, args);
      readsInFlight.set(key, sent);
      const forget = () => {
        if (readsInFlight.get(key) === sent) readsInFlight.delete(key);
      };
      sent.then(forget, forget);
      return sent.then(own);
    },

    listen<T>(event: string, handler: (e: TransportEvent<T>) => void): Promise<Unlisten> {
      const own = handler as (e: TransportEvent<unknown>) => void;
      let set = handlers.get(event);
      if (!set) {
        set = new Set();
        handlers.set(event, set);
      }
      set.add(own);
      ensureSource();
      addSourceListener(event);
      return Promise.resolve(() => {
        const current = handlers.get(event);
        if (!current?.delete(own) || current.size > 0) return;
        handlers.delete(event);
        if (event !== JOB_DONE) removeSourceListener(event);
      });
    },

    // /api/file answers Range, so a media element streams it as it is.
    mediaUrl: (path) => Promise.resolve(`${base}/api/file?${query({ p: path })}`),

    isNative: () => false,

    originalNames: (paths) => namesByBatch.get(paths) ?? paths.map((path) => originalNames.get(path)),

    async openDialog(options) {
      if (options.directory) {
        throw "A folder cannot be picked in the browser; use lib/projectPicker.";
      }
      const files = await chooseFiles(options);
      if (!files || files.length === 0) return null;
      const paths = await uploadAll(files);
      return options.multiple ? paths : paths[0];
    },

    saveDialog(options) {
      return Promise.resolve(`exports/${baseName(options.defaultPath ?? "export.wav")}`);
    },

    async confirm(message) {
      return Boolean(await Promise.resolve(env.document.defaultView?.confirm(message)));
    },

    onFileDrop(handler, onError) {
      const doc = env.document;
      const over = (e: DragEvent) => {
        if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
      };
      const drop = (e: DragEvent) => {
        const files = [...(e.dataTransfer?.files ?? [])];
        if (files.length === 0) return;
        e.preventDefault();
        uploadAll(files).then(handler, (error: unknown) => {
          const message = typeof error === "string" ? error : messageOf(error);
          if (onError) onError(message);
          // eslint-disable-next-line no-console
          else console.error(`Upload failed: ${message}`);
        });
      };
      doc.addEventListener("dragover", over);
      doc.addEventListener("drop", drop);
      return Promise.resolve(() => {
        doc.removeEventListener("dragover", over);
        doc.removeEventListener("drop", drop);
      });
    },

    reveal(path) {
      const link = env.document.createElement("a");
      link.href = `${base}/api/exports/${encodeURIComponent(baseName(path))}?${query({})}`;
      link.download = baseName(path);
      link.click();
      return Promise.resolve();
    },

    // Where the browser can write a file the person picks (Chromium's File
    // System Access), the archive streams into it, so a refusal is shown in
    // words before a byte is written and nothing is held in memory. Elsewhere
    // the browser's own download takes it, which shows a refusal only as a
    // failed download.
    async downloadProject(name, prepare) {
      const url = `${base}/api/archive`;
      const fileName = `${zipStem(name)}.zip`;
      const win = env.document.defaultView as SaveFileWindow | null;
      if (typeof win?.showSaveFilePicker !== "function") {
        await prepare?.();
        const link = env.document.createElement("a");
        link.href = url;
        link.download = fileName;
        link.click();
        return "started";
      }
      // The picker waits on the person; the project may change meanwhile,
      // and this route always sends the one open now.
      const ticket = pageTicket();
      let handle: SaveFileHandle;
      try {
        handle = await win.showSaveFilePicker({
          suggestedName: fileName,
          types: [{ description: "ZIP archive", accept: { "application/zip": [".zip"] } }],
        });
      } catch (e) {
        if (e instanceof DOMException && e.name === "AbortError") return "cancelled";
        throw messageOf(e);
      }
      // The picker has made an empty file: anything that stops the download
      // from here on takes it away again, where the browser lets it.
      const discard = () => handle.remove?.().catch(() => undefined);
      let response: Response;
      try {
        if (!ticket.current()) throw DOWNLOAD_PROJECT_CHANGED;
        await prepare?.();
        if (!ticket.current()) throw DOWNLOAD_PROJECT_CHANGED;
        response = await env.fetch(url, {
          method: "GET",
          credentials: "same-origin",
          signal: ticket.signal,
        });
      } catch (e) {
        await discard();
        throw e;
      }
      if (!response.ok || !response.body) {
        const message = response.ok ? "The server sent no archive." : await errorOf(response);
        await discard();
        throw message;
      }
      try {
        const writable = await handle.createWritable();
        // A failed read aborts the file, which then keeps nothing.
        await response.body.pipeTo(writable);
      } catch (e) {
        await discard();
        throw `The download stopped before the end: ${messageOf(e)}`;
      }
      return "started";
    },
  };
}

/** The open project changed between the save picker and the download. */
export const DOWNLOAD_PROJECT_CHANGED =
  "The project changed before the download began. Download it again from the project you want.";

/** The parts of Chromium's File System Access the project download uses. */
interface SaveFileHandle {
  createWritable(): Promise<WritableStream<Uint8Array>>;
  /** Chromium only, and not in every version. */
  remove?(): Promise<void>;
}
type SaveFileWindow = Window & {
  showSaveFilePicker?(options: {
    suggestedName: string;
    types: { description: string; accept: Record<string, string[]> }[];
  }): Promise<SaveFileHandle>;
};

/**
 * A file name's stem from a project's name: the characters every system
 * takes, the rest as `_`, and "project" for none (the server names the
 * folder inside the same way).
 */
export function zipStem(name: string): string {
  const stem = baseName(name.trim())
    .replace(/\.zip$/i, "")
    .replace(/[^A-Za-z0-9 ._-]/g, "_")
    .replace(/^[ .]+|[ .]+$/g, "")
    .slice(0, 100);
  return stem === "" ? "project" : stem;
}

/**
 * The server's own session (ADR 0013 §2, §9 row 10). The browser signs in
 * with Supabase (`lib/signIn`) and trades each access token it gets,
 * the first and every refresh, for the server's HttpOnly session cookie at
 * `POST /auth/session`; `end` is `POST /api/sign-out`. Here because it is
 * a `fetch`, and this is the module that makes them.
 */
export interface ServerSession {
  /** Start or renew the session for `accessToken`. Rejects with the server's error string. */
  start(accessToken: string): Promise<void>;
  /** End the session; a session already gone is not an error. */
  end(): Promise<void>;

  /**
   * Whether the signed-in person may use the app or waits for a place
   * (`GET /api/account`, #1194). Asking is what admits them when there is
   * room, so it is asked after each sign-in and again on request.
   */
  account(): Promise<AccountStatus>;
  /**
   * Delete the account and everything in it (`POST /api/account/delete`,
   * #1195). The server only does it within 10 minutes of an emailed-link
   * sign-in; older, it answers `signInAgain` and deletes nothing. Any other
   * refusal (work still running, the server unable to reach Supabase)
   * rejects with the server's error string.
   */
  deleteAccount(): Promise<DeleteAnswer>;
}

export type AccountStatus = { status: "active" } | { status: "waitlisted"; position: number };

export type DeleteAnswer = { kind: "deleted" } | { kind: "signInAgain"; message: string };

/** A `ServerSession` over `env`'s fetch; `serverSession` below uses the browser's. */
export function createServerSession(
  env: Pick<HttpTransportEnv, "fetch" | "base"> & {
    /** Told when the person signs in or out, so no read of another session's is shared. */
    onSessionChange?: () => void;
    /**
     * Told when the person signs out, so nothing still waiting from their
     * session goes out under the next one. Not on a sign-in: the hourly
     * renewal of the same session is one too.
     */
    onSessionEnd?: () => void;
  },
): ServerSession {
  const base = env.base ?? "";
  async function call(
    method: "GET" | "POST",
    path: string,
    headers: Record<string, string> = {},
  ): Promise<Response> {
    try {
      return await env.fetch(`${base}${path}`, { method, credentials: "same-origin", headers });
    } catch (e) {
      throw messageOf(e);
    }
  }
  const post = (path: string, headers: Record<string, string> = {}) => call("POST", path, headers);
  return {
    // Told before and after: a read sent with the old cookie while the
    // request is on its way is not shared with one asked once the new
    // cookie is set. Telling sends nothing, so the hourly renewal of the
    // same person's session costs no requests.
    async start(accessToken) {
      env.onSessionChange?.();
      try {
        const response = await post("/auth/session", { Authorization: `Bearer ${accessToken}` });
        if (!response.ok) throw await errorOf(response);
      } finally {
        env.onSessionChange?.();
      }
    },
    async end() {
      env.onSessionChange?.();
      env.onSessionEnd?.();
      try {
        const response = await post("/api/sign-out");
        if (!response.ok && response.status !== 401) throw await errorOf(response);
      } finally {
        env.onSessionChange?.();
      }
    },
    async account() {
      const response = await call("GET", "/api/account");
      if (!response.ok) throw await errorOf(response);
      const body = (await response.json()) as { status?: unknown; position?: unknown };
      if (body.status === "waitlisted") {
        return { status: "waitlisted", position: typeof body.position === "number" ? body.position : 0 };
      }
      return { status: "active" };
    },
    async deleteAccount() {
      const response = await post("/api/account/delete");
      if (response.ok) return { kind: "deleted" };
      const { message, body } = await failureOf(response);
      if (response.status === 403 && body?.signInAgain === true) return { kind: "signInAgain", message };
      throw message;
    },
  };
}

export const serverSession: ServerSession = createServerSession({
  fetch: (...a) => globalThis.fetch(...a),
  // Sign-out does not reload the page, so the next person in this tab must
  // not be handed the last one's answers.
  onSessionChange: () => shared?.forgetSharedReads(),
  onSessionEnd: () => shared?.sessionEnded(),
});

/**
 * The browser build's transport. The globals are read on first use, not
 * at import, because the desktop bundle and jsdom import this module too
 * and jsdom has no `EventSource`.
 */
let shared: HttpTransport | null = null;
function browser(): HttpTransport {
  shared ??= createHttpTransport({
    fetch: (...a) => globalThis.fetch(...a),
    EventSource: globalThis.EventSource,
    document: globalThis.document,
    onNotice: (notice) => serverNotices.report(notice),
    onAnswered: () => serverNotices.answered(),
  });
  return shared;
}

export const httpTransport: Transport = {
  invoke: (command, args) => browser().invoke(command, args),
  listen: (event, handler) => browser().listen(event, handler),
  mediaUrl: (path) => browser().mediaUrl(path),
  isNative: () => false,
  originalNames: (paths) => browser().originalNames(paths),
  openDialog: (options) => browser().openDialog(options),
  saveDialog: (options) => browser().saveDialog(options),
  confirm: (message) => browser().confirm(message),
  onFileDrop: (handler, onError) => browser().onFileDrop(handler, onError),
  reveal: (path) => browser().reveal(path),
  downloadProject: (name, prepare) => browser().downloadProject(name, prepare),
};
