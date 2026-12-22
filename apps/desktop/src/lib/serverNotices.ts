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
 *   render minutes, is used up until `resetsAt`.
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
}

export function createNoticeChannel(): NoticeChannel {
  const listeners = new Set<(notice: ServerNotice) => void>();
  return {
    report(notice) {
      for (const listener of [...listeners]) listener(notice);
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/** The browser build's channel: `httpTransport` reports to it, `BrowserSignIn` listens. */
export const serverNotices: NoticeChannel = createNoticeChannel();
