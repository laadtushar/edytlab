/**
 * The bot-check page: Cloudflare Turnstile on an origin of its own, framed by
 * the sign-in page (see `lib/botCheck` for why it is not on the app's
 * origin). Built on its own by `vite.check.config.ts` into `dist-check/`,
 * which the operator serves on the check origin with its own CSP; it never
 * goes into the app's `--web-root`.
 *
 * It keeps nothing: no storage, no cookies, no requests of its own. It posts
 * Turnstile's results to the one app origin fixed at build time, and takes
 * one message back from it: `reset`, after a token is used.
 */

import type { CheckMessage } from "../lib/botCheck";

/** The part of Turnstile's client API this page uses. */
export interface Turnstile {
  render(
    container: HTMLElement,
    options: Record<string, unknown>,
  ): string | undefined;
  reset(widgetId?: string): void;
}

export interface CheckPageOptions {
  /** The widget's site key (public). */
  siteKey: string;
  /** The only origin results are posted to and `reset` is taken from. */
  appOrigin: string;
  /** Where the widget goes. */
  container: HTMLElement;
  /** The window that framed this page. */
  parent: Pick<Window, "postMessage">;
  /** Where `reset` arrives. */
  self: Pick<Window, "addEventListener">;
  /** Turnstile, once its script has loaded. */
  turnstile: Turnstile;
}

/** Render the widget and wire its callbacks to the app. Returns the widget id. */
export function startCheckPage(options: CheckPageOptions): string | undefined {
  const { siteKey, appOrigin, container, parent, self, turnstile } = options;
  const send = (message: CheckMessage) =>
    parent.postMessage(message, appOrigin);
  const id = turnstile.render(container, {
    sitekey: siteKey,
    // Managed mode decides when to ask. Dark, like the app (styles.css
    // sets `color-scheme: dark` whatever the system says).
    theme: "dark",
    callback: (token: string) => send({ type: "token", token }),
    "error-callback": (code: unknown) => {
      send({ type: "error", code: String(code ?? "") });
      // Handled: Turnstile then does not throw the error to the console.
      return true;
    },
    "expired-callback": () => send({ type: "expired" }),
    "timeout-callback": () => send({ type: "timeout" }),
    "unsupported-callback": () => send({ type: "unsupported" }),
  });
  self.addEventListener("message", (event: MessageEvent) => {
    if (event.origin !== appOrigin || event.source !== parent) return;
    const data: unknown = event.data;
    if (
      typeof data === "object" &&
      data !== null &&
      (data as { type?: unknown }).type === "reset"
    ) {
      turnstile.reset(id);
    }
  });
  send({ type: "ready" });
  return id;
}

/** Turnstile's script, loaded explicitly so its callback is defined first. */
export const TURNSTILE_SCRIPT =
  "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&onload=edytlabCheckLoaded";
