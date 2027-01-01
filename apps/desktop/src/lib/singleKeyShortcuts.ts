/**
 * Whether single-character shortcuts are on (#1456 item 4, WCAG 2.1.4).
 *
 * Keys such as L (loop), 0 (reset zoom) and ? fire from anywhere outside a
 * text field. Someone using speech input, or type-ahead in a list, sets
 * them off by accident, so they can be turned off. They are on unless
 * turned off, and the choice is kept on this machine in `localStorage`,
 * as the chat's tool toggles are (`CapabilitiesMenu.tsx`).
 *
 * Only character keys count: Space and the arrow, Home, End and Escape
 * keys are not characters and stay on, and a chord with Ctrl, Cmd or Alt
 * is not a single key.
 */

const STORAGE_KEY = "edytlab.shortcuts.singleKey";

/** The choice made in this session, which holds even if storage failed. */
let chosen: boolean | null = null;

/** True unless single-character shortcuts were turned off on this machine. */
export function singleKeyShortcutsOn(): boolean {
  if (chosen !== null) return chosen;
  try {
    return localStorage.getItem(STORAGE_KEY) !== "off";
  } catch {
    // Storage that cannot be read (private mode) keeps the default.
    return true;
  }
}

/** Turns single-character shortcuts on or off on this machine. */
export function setSingleKeyShortcutsOn(on: boolean): void {
  chosen = on;
  try {
    if (on) localStorage.removeItem(STORAGE_KEY);
    else localStorage.setItem(STORAGE_KEY, "off");
  } catch {
    // A failed write is not fatal; `chosen` holds it until reload.
  }
}

/** True for a key that is one printable character with no Ctrl, Cmd or Alt. */
export function isCharacterKey(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey">): boolean {
  return e.key.length === 1 && e.key !== " " && !e.ctrlKey && !e.metaKey && !e.altKey;
}
