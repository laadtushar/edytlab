/**
 * Signing back in after the hosted server restarts (#1352).
 *
 * The server keeps its sessions in memory, so a restart ends every one and
 * the next call answers 401. The browser still holds its Supabase session,
 * so the sign-in page reloads instead of asking for a new email link: the
 * reload trades that session for a new server one, and the app reopens the
 * project the person was in. Both marks live in the tab's `sessionStorage`,
 * so they belong to the one tab that reloaded.
 */

/** Set before the reload; the app reopens its most recent project once and clears it. */
export const REOPEN_AFTER_RESTART = "edytlab-reopen-after-restart";

/** When the page last reloaded for this; a second end within a minute asks the person instead of looping. */
export const RELOADED_FOR_RESTART_AT = "edytlab-reloaded-for-restart-at";

export const RELOAD_AGAIN_AFTER_MS = 60 * 1000;

export type TabStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/**
 * Whether the page may reload now; marks the reload when it may. A storage
 * that refuses (a private window) means no: without the mark a server that
 * keeps ending sessions would reload the page for ever.
 */
export function mayReloadForRestart(storage: TabStorage | undefined, now: number): boolean {
  if (!storage) return false;
  try {
    const last = Number(storage.getItem(RELOADED_FOR_RESTART_AT));
    if (Number.isFinite(last) && last > 0 && now - last < RELOAD_AGAIN_AFTER_MS) return false;
    storage.setItem(RELOADED_FOR_RESTART_AT, String(now));
    storage.setItem(REOPEN_AFTER_RESTART, "1");
    return true;
  } catch {
    return false;
  }
}

/** Whether the app should reopen its most recent project, once: reading clears the mark. */
export function takeReopenAfterRestart(storage: TabStorage | undefined): boolean {
  if (!storage) return false;
  try {
    const set = storage.getItem(REOPEN_AFTER_RESTART) === "1";
    storage.removeItem(REOPEN_AFTER_RESTART);
    return set;
  } catch {
    return false;
  }
}

/** The tab's `sessionStorage`, or none where reading it throws (some private windows). */
export function sessionStorageIfAny(): TabStorage | undefined {
  try {
    return globalThis.sessionStorage;
  } catch {
    return undefined;
  }
}

/** Waits before each try after the first, in milliseconds: about four seconds in all. */
export const REOPEN_WAITS_MS = [250, 500, 1000, 2000];

/**
 * Runs `open`, and again after each of [`REOPEN_WAITS_MS`] while it fails and
 * `cancelled` is false; rejects with the last failure. Every failure is tried
 * again, not only the server's "still working": the page sees only the
 * message, and opening the same project twice opens it once.
 */
export async function retryReopen(
  open: () => Promise<void>,
  cancelled: () => boolean,
  waits: readonly number[] = REOPEN_WAITS_MS,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((r) => setTimeout(r, ms)),
): Promise<void> {
  for (let attempt = 0; ; attempt += 1) {
    try {
      await open();
      return;
    } catch (e) {
      if (attempt >= waits.length || cancelled()) throw e;
      await sleep(waits[attempt]);
      if (cancelled()) return;
    }
  }
}

/** How long the person must have left the page alone before it reloads under them. */
export const QUIET_FOR_MS = 1_500;
/** How often the wait looks again. */
const QUIET_CHECK_MS = 500;

/** Input types a person types text into. */
const TEXT_INPUTS = new Set(["text", "search", "email", "url", "tel", "number", "password"]);

/**
 * Whether reloading now would throw away text the person typed and has not
 * sent: any text box with something in it (the chat's), or the field they
 * are typing in (a name being changed). A reload keeps neither.
 */
export function unsentText(doc: Document): boolean {
  for (const box of doc.querySelectorAll("textarea")) {
    if (!box.disabled && !box.readOnly && box.value.trim() !== "") return true;
  }
  const active = doc.activeElement;
  if (active instanceof (doc.defaultView ?? globalThis).HTMLInputElement) {
    return TEXT_INPUTS.has(active.type) && !active.readOnly && active.value.trim() !== "";
  }
  return false;
}

/**
 * Calls `then` at the first quiet moment: no text waiting to be sent, no
 * button or finger held down (a drag), and nothing pressed, typed or
 * scrolled for `quietForMs`, or the tab is out of sight. Answers a function
 * that stops waiting.
 */
export function waitForQuiet(
  doc: Document,
  then: () => void,
  quietForMs: number = QUIET_FOR_MS,
  now: () => number = () => Date.now(),
): () => void {
  let last = now();
  let held = false;
  const touched = () => {
    last = now();
  };
  const down = () => {
    held = true;
    touched();
  };
  const up = () => {
    held = false;
    touched();
  };
  const moved = (e: Event) => {
    // A drag that began before the wait did: a move with a button down.
    if ((e as PointerEvent).buttons) held = true;
    touched();
  };
  const events: [string, (e: Event) => void][] = [
    ["keydown", touched],
    ["input", touched],
    ["wheel", touched],
    ["pointerdown", down],
    ["pointerup", up],
    ["pointercancel", up],
    ["pointermove", moved],
  ];
  for (const [name, listener] of events) doc.addEventListener(name, listener, true);
  let timer: ReturnType<typeof setInterval> | null = null;
  const stop = () => {
    if (timer !== null) clearInterval(timer);
    timer = null;
    for (const [name, listener] of events) doc.removeEventListener(name, listener, true);
  };
  const check = () => {
    if (held || unsentText(doc)) return;
    if (!doc.hidden && now() - last < quietForMs) return;
    stop();
    then();
  };
  timer = setInterval(check, QUIET_CHECK_MS);
  return stop;
}

/** The user id (`sub`) a Supabase access token was issued to, or `null` if it cannot be read. */
export function personOf(token: string): string | null {
  try {
    const part = token.split(".")[1];
    if (!part) return null;
    const json = atob(part.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(part.length / 4) * 4, "="));
    const sub = (JSON.parse(json) as { sub?: unknown }).sub;
    return typeof sub === "string" ? sub : null;
  } catch {
    return null;
  }
}

/**
 * The chat message whose turn has not finished (#1377), as
 * `{ text, at, failedAt?, person, project }`. A restart ends every turn on
 * the server, and the reload that follows drops the chat; this lets the page
 * give the message back, to the same person in the same project only. It is
 * never sent again by itself: the turn may already have made edits and spent
 * the person's API credit.
 */
export const TURN_IN_FLIGHT = "edytlab-turn-in-flight";

/**
 * How long before the reload a send may have failed and still count as cut
 * off. The send fails the moment the server dies; the reload comes once it
 * is back, after the stream's waits (30 s at most) and a quiet moment.
 */
export const CUT_OFF_FAILED_WITHIN_MS = 5 * 60 * 1000;

/** Who sent a message and in which project: both must match to give it back. */
export type TurnOwner = { person: string | null; project: string | null };

/** A message a restart cut off, as `takeCutOffTurn` hands it over. */
export type CutOffTurn = TurnOwner & { text: string };

type TurnRecord = CutOffTurn & { at: number; failedAt?: number };

const nameOrNull = (v: unknown): string | null => (typeof v === "string" ? v : null);

function readTurn(storage: TabStorage): TurnRecord | null {
  const raw = storage.getItem(TURN_IN_FLIGHT);
  if (raw === null) return null;
  try {
    const value = JSON.parse(raw) as Record<string, unknown>;
    if (typeof value.text !== "string" || typeof value.at !== "number") return null;
    const turn: TurnRecord = {
      text: value.text,
      at: value.at,
      person: nameOrNull(value.person),
      project: nameOrNull(value.project),
    };
    if (typeof value.failedAt === "number") turn.failedAt = value.failedAt;
    return turn;
  } catch {
    return null;
  }
}

/** Notes `text` as the message whose turn is starting; replaces any earlier one. */
export function rememberTurn(storage: TabStorage | undefined, text: string, owner: TurnOwner, now: number): void {
  try {
    storage?.setItem(TURN_IN_FLIGHT, JSON.stringify({ text, at: now, ...owner }));
  } catch {
    // Storage refused (a private window): nothing to give back after a reload.
  }
}

/**
 * Notes that the turn's send failed. Kept, not cleared: a send the server
 * never answered because it died fails here too, before the page knows of
 * the restart.
 */
export function turnFailed(storage: TabStorage | undefined, now: number): void {
  if (!storage) return;
  try {
    const turn = readTurn(storage);
    if (turn) storage.setItem(TURN_IN_FLIGHT, JSON.stringify({ ...turn, failedAt: now }));
  } catch {
    // As in `rememberTurn`.
  }
}

/** Forgets the turn: it finished, or the person signed out, was deleted or must sign in again. */
export function turnEnded(storage: TabStorage | undefined): void {
  try {
    storage?.removeItem(TURN_IN_FLIGHT);
  } catch {
    // As in `rememberTurn`.
  }
}

/**
 * The message a restart cut off, once, or null; reading forgets it either
 * way. Cut off means the page reloaded for a restart after the message was
 * sent, while its turn was still running or within
 * [`CUT_OFF_FAILED_WITHIN_MS`] of its send failing. Any other reload (the
 * person's own, with a turn the server still runs) gives nothing back.
 * Taken as the page loads; given back only by `cutOffFor`, once the
 * project is open.
 */
export function takeCutOffTurn(storage: TabStorage | undefined): CutOffTurn | null {
  if (!storage) return null;
  try {
    const turn = readTurn(storage);
    storage.removeItem(TURN_IN_FLIGHT);
    if (!turn) return null;
    const reloadedAt = Number(storage.getItem(RELOADED_FOR_RESTART_AT));
    if (!Number.isFinite(reloadedAt) || reloadedAt <= turn.at) return null;
    if (turn.failedAt !== undefined && reloadedAt - turn.failedAt > CUT_OFF_FAILED_WITHIN_MS) return null;
    return { text: turn.text, person: turn.person, project: turn.project };
  } catch {
    return null;
  }
}

/** The text of `turn` if it belongs to `owner`: the same signed-in person, in the same open project. */
export function cutOffFor(turn: CutOffTurn, owner: TurnOwner): string | null {
  if (turn.person === null || turn.project === null) return null;
  return turn.person === owner.person && turn.project === owner.project ? turn.text : null;
}

/**
 * Who this tab is signed in as, by the id the sign-in gate traded last
 * (`personOf`); null when signed out, and always on the desktop. Set by the
 * gate, read by the chat to tie a kept message to its sender.
 */
let signedInAs: string | null = null;

export function setTabPerson(person: string | null): void {
  signedInAs = person;
}

export function tabPerson(): string | null {
  return signedInAs;
}
