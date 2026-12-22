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
 * - `fileUrl` is `GET /api/file`, which answers `Range` for WaveSurfer.
 * - The open dialog and file drops upload each file (`PUT /api/uploads/:name`)
 *   and hand over the staged paths the server answers with; `originalName`
 *   gives back each one's name as chosen, for the track (#1282). Picking a
 *   project folder is not a transport call on the web (`lib/projectPicker`).
 * - `saveDialog` names a file in the project's `exports/`, which the server
 *   resolves; `reveal` then downloads it from `GET /api/exports/:name`.
 *
 * The server side of this is ADR 0013 §9 rows 3 to 5, not built yet. Where
 * the ADR leaves a shape open, this file picks one and the server must
 * match it: `job://done` carries `{job, result}` or `{job, error}`, an
 * upload answers `{path}`, and the project id is whatever `open_project`
 * (`path`) or `save_project_as` (`dest`) was last called with successfully,
 * since on the web those arguments are project ids (§7).
 */

import { noticeFor, serverNotices, type FailureBody, type ServerNotice } from "../serverNotices";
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
}

/** What `job://done` carries: the 202's job id and the outcome. */
interface JobDone {
  job: string;
  result?: unknown;
  error?: string;
}

interface Outcome {
  ok: boolean;
  value: unknown;
}

const JOB_DONE = "job://done";
/** Outcomes that arrived before their 202 did; the server keeps one 10 minutes. */
const EARLY_OUTCOMES_KEPT = 64;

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
export function createHttpTransport(env: HttpTransportEnv): Transport {
  const base = env.base ?? "";
  let project: string | null = null;

  /** Event name to the app's handlers. `job://done` is also read here. */
  const handlers = new Map<string, Set<(e: TransportEvent<unknown>) => void>>();
  let source: EventSource | null = null;
  /** The listener added to `source` for each event name, to remove it again. */
  const sourceListeners = new Map<string, (e: MessageEvent) => void>();

  const pendingJobs = new Map<string, (o: Outcome) => void>();

  /** The error string to reject with; tells `onNotice` when the failure concerns the page. */
  async function rejectionOf(response: Response): Promise<string> {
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
    const listener = (e: MessageEvent) => dispatch(name, String(e.data));
    sourceListeners.set(name, listener);
    source.addEventListener(name, listener);
  }

  function removeSourceListener(name: string) {
    const listener = sourceListeners.get(name);
    if (!source || !listener) return;
    source.removeEventListener(name, listener);
    sourceListeners.delete(name);
  }

  /** Open the page's one stream, for the current project, if it is not open. */
  function ensureSource() {
    if (source) return;
    source = new env.EventSource(`${base}/api/events?${query({})}`, { withCredentials: true });
    addSourceListener(JOB_DONE);
    for (const name of handlers.keys()) addSourceListener(name);
  }

  /** The stream names its project; a new project needs a new stream. */
  function setProject(next: string) {
    if (next === project) return;
    project = next;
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
   * Each staged path's name on the person's machine, for `originalName`: the
   * server stores an upload under a name of its own (#1282). One entry per
   * upload this page made, which a session keeps in the dozens.
   */
  const originalNames = new Map<string, string>();

  /** Stage one file on the server; resolves with the path a command can take. */
  async function upload(file: File): Promise<string> {
    let response: Response;
    try {
      response = await env.fetch(`${base}/api/uploads/${encodeURIComponent(file.name)}`, {
        method: "PUT",
        credentials: "same-origin",
        headers: headers({ "Content-Type": file.type || "application/octet-stream" }),
        body: file,
      });
    } catch (e) {
      throw messageOf(e);
    }
    if (!response.ok) throw await rejectionOf(response);
    const { path } = (await response.json()) as { path: string };
    originalNames.set(path, file.name);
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

  return {
    async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      ensureSource();
      let response: Response;
      try {
        response = await env.fetch(`${base}/api/cmd/${encodeURIComponent(command)}`, {
          method: "POST",
          credentials: "same-origin",
          headers: headers({ "Content-Type": "application/json" }),
          body: JSON.stringify(args ?? {}),
        });
      } catch (e) {
        throw messageOf(e);
      }
      if (!response.ok) throw await rejectionOf(response);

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

    fileUrl: (path) => `${base}/api/file?${query({ p: path })}`,

    // /api/file answers Range, so a media element streams it as it is.
    mediaUrl: (path) => Promise.resolve(`${base}/api/file?${query({ p: path })}`),

    isNative: () => false,

    originalName: (path) => originalNames.get(path),

    async openDialog(options) {
      if (options.directory) {
        throw "A folder cannot be picked in the browser; use lib/projectPicker.";
      }
      const files = await chooseFiles(options);
      if (!files || files.length === 0) return null;
      const paths = await Promise.all(files.map(upload));
      return options.multiple ? paths : paths[0];
    },

    saveDialog(options) {
      return Promise.resolve(`exports/${baseName(options.defaultPath ?? "export.wav")}`);
    },

    async confirm(message) {
      return Boolean(await Promise.resolve(env.document.defaultView?.confirm(message)));
    },

    onFileDrop(handler) {
      const doc = env.document;
      const over = (e: DragEvent) => {
        if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
      };
      const drop = (e: DragEvent) => {
        const files = [...(e.dataTransfer?.files ?? [])];
        if (files.length === 0) return;
        e.preventDefault();
        Promise.all(files.map(upload)).then(handler, (error: unknown) => {
          // No error surface reaches here: the drop handler takes paths only.
          // eslint-disable-next-line no-console
          console.error(`Upload failed: ${messageOf(error)}`);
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
  };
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
export function createServerSession(env: Pick<HttpTransportEnv, "fetch" | "base">): ServerSession {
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
    async start(accessToken) {
      const response = await post("/auth/session", { Authorization: `Bearer ${accessToken}` });
      if (!response.ok) throw await errorOf(response);
    },
    async end() {
      const response = await post("/api/sign-out");
      if (!response.ok && response.status !== 401) throw await errorOf(response);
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
});

/**
 * The browser build's transport. The globals are read on first use, not
 * at import, because the desktop bundle and jsdom import this module too
 * and jsdom has no `EventSource`.
 */
let shared: Transport | null = null;
function browser(): Transport {
  shared ??= createHttpTransport({
    fetch: (...a) => globalThis.fetch(...a),
    EventSource: globalThis.EventSource,
    document: globalThis.document,
    onNotice: (notice) => serverNotices.report(notice),
  });
  return shared;
}

export const httpTransport: Transport = {
  invoke: (command, args) => browser().invoke(command, args),
  listen: (event, handler) => browser().listen(event, handler),
  fileUrl: (path) => browser().fileUrl(path),
  mediaUrl: (path) => browser().mediaUrl(path),
  isNative: () => false,
  originalName: (path) => browser().originalName(path),
  openDialog: (options) => browser().openDialog(options),
  saveDialog: (options) => browser().saveDialog(options),
  confirm: (message) => browser().confirm(message),
  onFileDrop: (handler) => browser().onFileDrop(handler),
  reveal: (path) => browser().reveal(path),
};
