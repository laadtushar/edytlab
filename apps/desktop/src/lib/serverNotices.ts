/**
 * Server answers that concern the whole page, not the one action that got
 * them (browser build, ADR 0013 §9 rows 8 to 10).
 *
 * A failed command still rejects with the server's bare error string, so the
 * place that called it shows the failure as it always has. Some failures
 * also say something about the session or the account, and those are read
 * here into a `ServerNotice` that the sign-in gate shows once, above the app:
 *
 * - 401: the server's session ended (expired or signed out in another tab).
 * - 403 from a command: the account may have moved to the waitlist or been
 *   deleted; the gate asks `GET /api/account` which.
 * - 429 with `Retry-After`: too many requests in a short time.
 * - 429 with a `limit` field and no `Retry-After`: a daily allowance, such as
 *   render time, is used up until `resetsAt`.
 * - 503 with `full: true`: every place on the server is in use (#1408).
 *   Any command the server answers afterwards had a place, so the transport
 *   then calls `answered()`, the channel tells the gate `room`, and the
 *   full notice goes (it is the one notice whose
 *   cause passes in seconds: a place frees as soon as a request ends).
 * - 507: the server's disk is nearly full, so new work is paused.
 * - 409 with `reload: true`: this tab's project is no longer the open one.
 *
 * Every other failure is the caller's alone and gives no notice.
 */

export type ServerNotice =
  | { kind: "signedOut" }
  | { kind: "accountCheck" }
  | { kind: "rate"; message: string; retryAfterSeconds: number | null }
  | { kind: "dailyLimit"; message: string; limit: string; resetsAt: string | null }
  | { kind: "serverFull"; retryAfterSeconds: number | null }
  /** A command was answered, so the server had a place for it: ends `serverFull`. */
  | { kind: "room" }
  | { kind: "storageFull"; message: string }
  | { kind: "reload"; message: string };

/** A failed response's JSON body, when it was one: the server's are `{"error": text, ...}`. */
export type FailureBody = Record<string, unknown> | null;

/** The notice for a failed response, or `null` when it concerns only its caller. */
export function noticeFor(
  status: number,
  body: FailureBody,
  message: string,
  retryAfter: string | null,
): ServerNotice | null {
  switch (status) {
    case 401:
      return { kind: "signedOut" };
    case 403:
      return { kind: "accountCheck" };
    case 409:
      return body?.reload === true ? { kind: "reload", message } : null;
    case 429: {
      if (retryAfter !== null) {
        const seconds = Number.parseInt(retryAfter, 10);
        return { kind: "rate", message, retryAfterSeconds: Number.isFinite(seconds) ? seconds : null };
      }
      if (typeof body?.limit === "string") {
        const resetsAt = typeof body.resetsAt === "string" ? body.resetsAt : null;
        return { kind: "dailyLimit", message, limit: body.limit, resetsAt };
      }
      return { kind: "rate", message, retryAfterSeconds: null };
    }
    case 503: {
      if (body?.full !== true) return null;
      const seconds = retryAfter === null ? Number.NaN : Number.parseInt(retryAfter, 10);
      return { kind: "serverFull", retryAfterSeconds: Number.isFinite(seconds) ? seconds : null };
    }
    case 507:
      return { kind: "storageFull", message };
    default:
      return null;
  }
}

/** A clock time in the reader's own zone, such as "00:00", for `resetsAt`; `null` if unreadable. */
export function localTime(iso: string, locale?: string): string | null {
  const when = new Date(iso);
  if (Number.isNaN(when.getTime())) return null;
  return when.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
}

/** One place the transport reports notices to and the gate listens on. */
export interface NoticeChannel {
  report(notice: ServerNotice): void;
  /** Calls `listener` with each notice from now on; returns a function that stops. */
  subscribe(listener: (notice: ServerNotice) => void): () => void;
  /** A command was answered, so the server had a place: ends a full notice. */
  answered(): void;
  /** The person closed the notice above the app. */
  dismissed(): void;
  /**
   * Whether `failure` is the refusal the daily-limit notice above the app
   * already says, so the place that called need not say it again.
   */
  saysAlready(failure: unknown): boolean;
}

export function createNoticeChannel(): NoticeChannel {
  const listeners = new Set<(notice: ServerNotice) => void>();
  /** The daily-limit refusal the notice above the app says now, if any. */
  let dailyShown: string | null = null;
  /** Whether the notice above the app says the server is full. */
  let fullShown = false;
  return {
    report(notice) {
      if (notice.kind !== "accountCheck") fullShown = notice.kind === "serverFull";
      // The gate shows one notice at a time: any other banner replaces a
      // daily-limit one, and a session that ended replaces the whole app.
      if (notice.kind === "dailyLimit") dailyShown = notice.message;
      else if (notice.kind !== "accountCheck") dailyShown = null;
      for (const listener of [...listeners]) listener(notice);
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    answered() {
      // Only the answer that ends a full notice reaches the gate.
      if (!fullShown) return;
      fullShown = false;
      for (const listener of [...listeners]) listener({ kind: "room" });
    },
    dismissed() {
      dailyShown = null;
      fullShown = false;
    },
    saysAlready(failure) {
      return dailyShown !== null && String(failure) === dailyShown;
    },
  };
}

/** The browser build's channel: `httpTransport` reports to it, `BrowserSignIn` listens. */
export const serverNotices: NoticeChannel = createNoticeChannel();

/** The errors `droppedWork` made: only those are the page's own, quiet drops. */
const dropped = new WeakSet<object>();

/**
 * The error for a read or a lane outline the transport did not send because
 * the page left its project or session (`pageTicket` in the http transport).
 * An `AbortError`, so code that already ignores aborts goes on doing so; and
 * marked, so `failureToShow` can tell it from any other abort, which may be
 * a real failure.
 */
export function droppedWork(message: string): DOMException {
  const error = new DOMException(message, "AbortError");
  dropped.add(error);
  return error;
}

/** Whether `failure` is a drop `droppedWork` made. */
export function isDroppedWork(failure: unknown): boolean {
  return typeof failure === "object" && failure !== null && dropped.has(failure);
}

/**
 * The text a caller shows for `failure`, or `null` when the daily-limit
 * notice above the app already says it: a render refused for the day was
 * shown twice, once there and once in the caller's red banner. Any other
 * failure is shown as before; the desktop has no notices, so it always is.
 * Also `null` for work the page dropped itself when it moved on
 * (`droppedWork`): nothing failed that the person needs to hear about.
 */
export function failureToShow(failure: unknown, notices: NoticeChannel = serverNotices): string | null {
  if (isDroppedWork(failure)) return null;
  return notices.saysAlready(failure) ? null : String(failure);
}
