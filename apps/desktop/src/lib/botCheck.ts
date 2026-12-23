/**
 * The bot check on the browser build's sign-in page: Cloudflare Turnstile,
 * whose token Supabase Auth asks for on `/otp` once its CAPTCHA protection is
 * on (`sendLink` in `lib/signIn`).
 *
 * Turnstile is a third-party script, and no third-party script runs on the
 * app's own origin: a script there could call `/api` with the session cookie
 * and read Supabase's refresh token from `localStorage`. So the widget runs on
 * a page of its own on another origin (`check/index.html`, built by
 * `vite.check.config.ts`), which the sign-in page frames. That page posts each
 * token to the app with `postMessage`. The app adds only that origin to its
 * CSP's `frame-src` (`edytlab-server --frame-src`). The design and the options
 * rejected are in "Bot check" in `docs/agents/frontend-state.md`.
 *
 * With no check origin in the build the check is off and links are sent
 * without a token, as before (a Supabase project with CAPTCHA off).
 */

/** What the check page tells the app. */
export type CheckMessage =
  /** The page and Turnstile loaded; the widget is on its way. */
  | { type: "ready" }
  /** A token for one Supabase call, good for about 300 s. */
  | { type: "token"; token: string }
  /** Turnstile's error code, such as `200500` (its frame could not load) or `600010`. */
  | { type: "error"; code: string }
  /** The token went unused for too long; a new one follows. */
  | { type: "expired" }
  /** An interactive challenge was left unanswered for too long. */
  | { type: "timeout" }
  /** This browser cannot run Turnstile. */
  | { type: "unsupported" };

/** What the app tells the check page: drop the used token and fetch a new one. */
export const RESET_MESSAGE = { type: "reset" } as const;

/** Longest token accepted. Turnstile's are around 1–2 KB; anything longer is not one. */
const MAX_TOKEN = 4096;
/** Turnstile tokens are URL-safe text; Cloudflare's dummy test token is `XXXX.DUMMY.TOKEN.XXXX`. */
const TOKEN_CHARS = /^[\w.\-:]+$/;
/** Turnstile error codes are digits, some with a trailing letter group; short. */
const CODE_CHARS = /^\w{1,32}$/;

/** The build's bot-check setting. */
export type BotCheckSetting =
  | { kind: "off" }
  | { kind: "on"; origin: string }
  /** Set, but not usable: sign-in stops with `reason` rather than go on without it. */
  | { kind: "wrong"; reason: string };

/**
 * The bot check the build asks for. Off when `VITE_BOT_CHECK_ORIGIN` is unset.
 * Otherwise it must be a bare origin, `https://host[:port]` (or
 * `http://localhost` / `http://127.0.0.1` for local tests), and not the app's
 * own origin: the check page runs a third-party script, which must never run
 * where the app's session lives.
 */
export function botCheckSetting(
  appOrigin: string,
  env: { VITE_BOT_CHECK_ORIGIN?: string } = import.meta.env,
): BotCheckSetting {
  const raw = env.VITE_BOT_CHECK_ORIGIN?.trim() ?? "";
  if (!raw) return { kind: "off" };
  const wrong = (why: string): BotCheckSetting => ({
    kind: "wrong",
    reason: `This build's bot check is set up wrongly (VITE_BOT_CHECK_ORIGIN ${why}).`,
  });
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return wrong("is not a URL");
  }
  const local = url.hostname === "localhost" || url.hostname === "127.0.0.1";
  if (!(url.protocol === "https:" || (url.protocol === "http:" && local))) {
    return wrong("must be https");
  }
  if (url.username || url.password || url.origin !== raw.replace(/\/$/, "")) {
    return wrong("must be an origin, with no path or query");
  }
  if (url.origin === appOrigin) return wrong("is the app's own origin");
  return { kind: "on", origin: url.origin };
}

/**
 * The check page's message in `event`, or `null` for anything else: another
 * origin, another window (a page that knows the origin but is not our frame),
 * or data that is not exactly one of {@link CheckMessage}.
 */
export function checkMessage(
  event: Pick<MessageEvent, "origin" | "source" | "data">,
  origin: string,
  frame: Window | null,
): CheckMessage | null {
  if (event.origin !== origin || frame === null || event.source !== frame)
    return null;
  const data: unknown = event.data;
  if (typeof data !== "object" || data === null || Array.isArray(data))
    return null;
  const message = data as Record<string, unknown>;
  switch (message.type) {
    case "ready":
    case "expired":
    case "timeout":
    case "unsupported":
      return { type: message.type };
    case "token": {
      const token = message.token;
      if (
        typeof token !== "string" ||
        token.length > MAX_TOKEN ||
        !TOKEN_CHARS.test(token)
      )
        return null;
      return { type: "token", token };
    }
    case "error": {
      const code = String(message.code ?? "");
      return { type: "error", code: CODE_CHARS.test(code) ? code : "unknown" };
    }
    default:
      return null;
  }
}

/** Why there is no token, in the words the sign-in page shows. */
export type CheckProblem = "blocked" | "failed" | "unsupported" | "timeout";

/** The problem a check message reports, or `null` for one that is not a problem. */
export function problemOf(message: CheckMessage): CheckProblem | null {
  switch (message.type) {
    case "error":
      // 200500: Turnstile's own frame could not load. 110*: the site key or
      // the hostname is wrong, which the person cannot fix either: both read
      // as "it could not load".
      return message.code.startsWith("200") || message.code.startsWith("110")
        ? "blocked"
        : "failed";
    case "unsupported":
      return "unsupported";
    case "timeout":
      return "timeout";
    default:
      return null;
  }
}

/** What the page says for each problem. */
export function problemText(problem: CheckProblem): string {
  switch (problem) {
    case "blocked":
      return (
        "The bot check could not load. It runs on challenges.cloudflare.com, which an ad blocker, " +
        "VPN or network filter may be blocking. Allow it, then press Try again."
      );
    case "failed":
      return "The bot check did not pass. Press Try again, or try another browser or network.";
    case "unsupported":
      return "This browser cannot run the bot check. Try an up-to-date browser.";
    case "timeout":
      return "The bot check timed out. Press Try again.";
  }
}
