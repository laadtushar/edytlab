/**
 * The launch-time question "is an API key stored?" (`has_api_key`).
 *
 * On the desktop a failure means the keychain could not be read, and the
 * app says so at once (#394). On the web there is no keychain: the server
 * holds the keys, and a failure there is the server not answering this
 * time, most often because the page ran past the per-person rate. The page
 * already shows that refusal in its notice row, and a second, red banner
 * about the key said the same thing twice (#1374). So the web asks again
 * after `WEB_KEY_CHECK_WAITS_MS`, and only the last failure is the
 * caller's to show.
 */

/** The waits before each new ask on the web: about 1.5 minutes in all. */
export const WEB_KEY_CHECK_WAITS_MS = [10_000, 30_000, 60_000];

export async function askForStoredKey(
  ask: () => Promise<boolean>,
  opts: {
    /** Whether this is the browser build. */
    web: boolean;
    /** Told once, at the first failure the web waits out. */
    onWaiting?: () => void;
    /** Whether to stop asking (the page went away). */
    cancelled?: () => boolean;
    sleep?: (ms: number) => Promise<void>;
  },
): Promise<boolean> {
  const sleep = opts.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  const waits = opts.web ? WEB_KEY_CHECK_WAITS_MS : [];
  for (let attempt = 0; ; attempt++) {
    try {
      return await ask();
    } catch (err) {
      if (attempt >= waits.length || opts.cancelled?.()) throw err;
      if (attempt === 0) opts.onWaiting?.();
      await sleep(waits[attempt]);
      if (opts.cancelled?.()) throw err;
    }
  }
}
