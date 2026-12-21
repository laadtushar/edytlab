// What every story does first, done the way a person does it.
import { K } from "../webdriver.mjs";

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export { K };

/** First launch: pick local Ollama (the fake model). Keyless, so the
 * blocking welcome closes as soon as it is chosen. */
export async function onboard(ctx) {
  const { d } = ctx;
  await d.waitFor("[data-testid='settings']");
  await sleep(600);
  await d.click("[data-testid='settings-provider-ollama']");
  await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { label: "welcome to close" });
  await dismissKeychainNotice(ctx);
}

/**
 * Close the "no Secret Service" warning, if the app is showing it.
 *
 * The harness has no Secret Service, so the app keeps settings in the
 * kernel keyring and says so once (#394); stories about something else
 * should not have it on screen. Dismissal is remembered in localStorage,
 * so a restart within a story does not show it again.
 */
export async function dismissKeychainNotice(ctx) {
  const p = await ctx.d.invoke("get_keychain_persistence");
  if (p?.persistent !== false) return;
  await ctx.d.waitFor("[data-testid='keychain-session-only']");
  await ctx.d.click("[data-testid='keychain-session-only'] button[aria-label='Dismiss warning']");
  await ctx.d.until(async () => (await ctx.d.count("[data-testid='keychain-session-only']")) === 0, { label: "keychain notice to close" });
}

/** Open Audio through the real file chooser, selecting `paths`. */
export async function openAudio(ctx, ...paths) {
  const answer = paths.length === 1 ? { path: paths[0] } : { paths };
  await ctx.chooseThrough("[data-testid='open-audio-button']", answer);
  await ctx.d.until(async () => (await ctx.d.count("[data-testid='timeline-lane']")) >= paths.length, {
    timeout: 30000,
    label: `${paths.length} lane(s)`,
  });
  await waitForWaveform(ctx);
}

/** Wait until a lane's waveform has ink on it. WaveSurfer draws into
 * shadow roots, so canvases are found through them. */
export async function waitForWaveform(ctx) {
  await ctx.d.until(() => ctx.d.exec(waveformHasInk), { timeout: 45000, label: "waveform ink" });
}

/** Runs in the page. */
export function waveformHasInk() {
  const lane = document.querySelector("[data-testid='timeline-lane']");
  if (!lane) return false;
  const canvases = [];
  const walk = (root) => {
    root.querySelectorAll("canvas").forEach((c) => canvases.push(c));
    root.querySelectorAll("*").forEach((e) => e.shadowRoot && walk(e.shadowRoot));
  };
  walk(lane);
  for (const c of canvases) {
    if (!c.width || !c.height) continue;
    const px = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    for (let i = 3; i < px.length; i += 4 * 61) if (px[i] > 0) return true;
  }
  return false;
}

/** The head shown in the status bar, lower-cased: WebDriver returns the
 * rendered text, and the bar uppercases it with CSS. */
export async function head(ctx) {
  return (await ctx.d.text("[data-testid='status-bar-head']")).replace(/^head\s*/i, "").trim().toLowerCase();
}

export async function waitForNewHead(ctx, before) {
  return ctx.d.until(async () => {
    const h = await head(ctx);
    return h && h !== before && !/no head/i.test(h) ? h : false;
  }, { timeout: 20000, label: `head to move from ${before}` });
}

/** Render the mix, which playback needs, and wait until it has loaded. */
export async function renderPreview(ctx) {
  await ctx.d.click("[data-testid='render-preview-button']");
  await ctx.d.until(async () => /ready/i.test(await ctx.d.text("[data-testid='status-bar-state']")) && (await ctx.d.count("[data-testid='status-bar-mix-stale']")) === 0, {
    timeout: 30000,
    label: "preview rendered",
  });
  await mixLoaded(ctx);
}

/** Wait until the transport holds the mix it was last given, which is
 * later than Preview answering. Play being enabled says nothing about
 * this: the previous mix keeps it enabled while the new one loads, and a
 * seek or a Play in that window acts on the old mix (#1119). The play
 * button's `data-mix-loaded` is the signal (Timeline.tsx). */
export async function mixLoaded(ctx, { timeout = 30000 } = {}) {
  await ctx.d.until(async () => (await ctx.d.attr("[data-testid='play-pause-button']", "data-mix-loaded")) === "true", {
    timeout,
    label: "the new mix to load",
  });
}

export function assert(cond, msg) {
  if (!cond) throw new Error(`assertion failed: ${msg}`);
}
