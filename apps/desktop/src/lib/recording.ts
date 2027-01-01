/**
 * Recording outcomes, as values rather than side effects (#248).
 *
 * These lived inline in `App.tsx` as `try { … } catch (e) {
 * console.error(…) }` — the only two handlers in the file that reported
 * to the console instead of the error banner, which is the app's single
 * error surface. In a packaged desktop build there is no console to
 * read, so a failed Record was indistinguishable from a dead button.
 *
 * They are here so the outcomes can be asserted: `App.tsx` mounts a
 * Tauri surface a unit test cannot render (#273), and these functions
 * are the part worth testing — the mapping from a bridge failure to
 * what the user is told.
 */

/**
 * The name for the next recorded track: "Recording N", one past the highest
 * N already in the session (#1201). The take's file is named by its bytes,
 * which is no name for a track.
 */
export function nextRecordingName(tracks: readonly { name: string }[]): string {
  let highest = 0;
  for (const t of tracks) {
    const m = /^Recording (\d+)$/.exec(t.name);
    if (m) highest = Math.max(highest, Number(m[1]));
  }
  return `Recording ${highest + 1}`;
}

/** What happened when the user pressed Record. */
export type StartOutcome =
  | { kind: "recording" }
  | { kind: "failed"; message: string };

/**
 * What happened when the user pressed Stop.
 *
 * `saveFailed` and `loadFailed` are deliberately distinct. If the WAV
 * was written but importing it failed, the take is **on disk** — naming
 * the path is far more useful than calling it lost. Only `saveFailed`
 * means the audio is actually gone.
 */
export type StopOutcome =
  | { kind: "loaded"; path: string; nodeId: string | null; warning?: string }
  | { kind: "saveFailed"; message: string }
  | { kind: "loadFailed"; path: string; message: string };

/** What the backend says about a finished take besides where it is (#1203). */
export interface TakeHealth {
  /** Seconds the writer fell too far behind to keep; 0 in a good take. */
  lost_sec?: number;
  /**
   * Seconds the system dropped before the take saw them (#1422; checked on
   * macOS, where the timestamps allow it); 0 in a good take.
   */
  dropped_sec?: number;
  /** Dropouts the system reported and recovered from; 0 in a good take. */
  dropouts?: number;
  /** Seconds into the take of the first dropped stretch or dropout, if any. */
  trouble_at_sec?: number | null;
  /** The input device reported an error during the take (unplugged, switched, broken). */
  device_error?: boolean;
  /** The take reached the longest a WAV file holds; the rest was not recorded. */
  too_long?: boolean;
}

/** `m:ss` for a position in a take. */
function clock(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/**
 * What to tell the user about a take that was added but is not whole, or
 * `undefined` for a good one. A take with a gap must not present exactly
 * like a clean one: the missing audio is not in the file, so what follows
 * a gap plays early, and nobody may listen back before the session moves on.
 */
export function takeWarning(health: TakeHealth): string | undefined {
  const parts: string[] = [];
  const lost = health.lost_sec ?? 0;
  if (lost > 0) {
    const secs = lost < 0.1 ? "less than 0.1" : lost.toFixed(1);
    parts.push(
      `${secs} s of it could not be written in time and is missing (the computer was too busy or the disk too slow)`,
    );
  }
  const dropped = health.dropped_sec ?? 0;
  const dropouts = health.dropouts ?? 0;
  if (dropped > 0 || dropouts > 0) {
    const at =
      health.trouble_at_sec != null ? ` from ${clock(health.trouble_at_sec)} in` : "";
    const what =
      dropped > 0
        ? `about ${dropped < 1 ? `${Math.max(1, Math.round(dropped * 1000))} ms` : `${dropped.toFixed(1)} s`} of audio never reached edytlab`
        : dropouts === 1
          ? "the system reported a dropout"
          : `the system reported ${dropouts} dropouts`;
    parts.push(`${what}${at} (the computer was too busy to keep up with the microphone)`);
  }
  if (health.device_error) {
    parts.push(
      "the microphone reported an error during it (it may have been unplugged or switched to another input)",
    );
  }
  if (health.too_long) {
    parts.push(
      "it reached the longest a recording file can hold (about 3 hours at 48 kHz stereo), so the rest was not recorded",
    );
  }
  if (parts.length === 0) return undefined;
  return `The take was added, but ${parts.join(", and ")}. Listen back before relying on it.`;
}

export async function startTake(start: () => Promise<unknown>): Promise<StartOutcome> {
  try {
    await start();
    return { kind: "recording" };
  } catch (e) {
    // No input device, permission denied, device busy — all reachable
    // from `recorder`, and all previously silent.
    return { kind: "failed", message: `Could not start recording: ${String(e)}` };
  }
}

export async function stopTake(
  stop: () => Promise<{ path: string } & TakeHealth>,
  load: (paths: string[]) => Promise<{ last_node_id: string | null }>,
): Promise<StopOutcome> {
  let saved: { path: string } & TakeHealth;
  try {
    saved = await stop();
  } catch (e) {
    const reason = String(e);
    // The backend keeps what it can and names the file ("it is kept at
    // …", "what was recorded … is in …"). Telling the person the take was
    // lost over a message that says where it is sends them away from it.
    const kept = /\bkept at\b|\bis in\b/.test(reason);
    return {
      kind: "saveFailed",
      message: kept
        ? `Recording stopped but could not be saved in the project: ${reason}`
        : `Recording stopped but could not be saved — the take was lost: ${reason}`,
    };
  }

  try {
    const { last_node_id } = await load([saved.path]);
    const warning = takeWarning(saved);
    return warning
      ? { kind: "loaded", path: saved.path, nodeId: last_node_id, warning }
      : { kind: "loaded", path: saved.path, nodeId: last_node_id };
  } catch (e) {
    return {
      kind: "loadFailed",
      path: saved.path,
      message:
        `Recording saved to ${saved.path}, but could not be added to the ` +
        `session: ${String(e)}`,
    };
  }
}

/**
 * What happened to a scheduled take (#225 §4).
 *
 * `timer_record` resolves when the take is saved, having already
 * written the WAV — so unlike `stopTake` there is no window where the
 * audio exists but the result does not. What it can still do is come
 * back cancelled, which is an outcome rather than a failure: the user
 * pressed Cancel, and no take was meant to exist.
 */
/** What `timer_record` answers. */
export interface TimerRecordResult extends TakeHealth {
  cancelled: boolean;
  /** The take, when one was recorded (a cancel mid-take included). */
  path?: string | null;
  /** Why a take cancelled mid-way could not be written. */
  error?: string | null;
}

export type TimerOutcome =
  | { kind: "loaded"; path: string; nodeId: string | null; warning?: string }
  | { kind: "cancelled" }
  | { kind: "failed"; message: string }
  | { kind: "loadFailed"; path: string; message: string };

/**
 * Arm an unattended take and report what became of it.
 *
 * Same split as `stopTake`: a take that was written but could not be
 * imported is **on disk**, and naming the path is far more useful than
 * calling it lost. Only `failed` means there is no audio.
 */
export async function scheduledTake(
  record: () => Promise<TimerRecordResult>,
  load: (paths: string[]) => Promise<{ last_node_id: string | null }>,
): Promise<TimerOutcome> {
  let result: TimerRecordResult;
  try {
    result = await record();
  } catch (e) {
    // No input device, a device that went away during the countdown,
    // already recording, or a schedule with neither half set.
    return { kind: "failed", message: `Scheduled recording failed: ${String(e)}` };
  }

  if (result.cancelled) {
    // Cancelled during the countdown: nothing was recorded. Cancelled
    // mid-take: what was already played is in the project (#1201), and it
    // is added like any take rather than left where nobody would find it.
    // A write that failed then is a lost take, and says so.
    if (result.error) {
      return {
        kind: "failed",
        message: `Scheduled recording cancelled, and what was recorded could not be saved: ${result.error}`,
      };
    }
    if (!result.path) return { kind: "cancelled" };
  } else if (!result.path) {
    return {
      kind: "failed",
      message: "Scheduled recording finished but reported no file.",
    };
  }

  try {
    const { last_node_id } = await load([result.path]);
    const warning = takeWarning(result);
    return warning
      ? { kind: "loaded", path: result.path, nodeId: last_node_id, warning }
      : { kind: "loaded", path: result.path, nodeId: last_node_id };
  } catch (e) {
    return {
      kind: "loadFailed",
      path: result.path,
      message:
        `Recording saved to ${result.path}, but could not be added to the ` +
        `session: ${String(e)}`,
    };
  }
}

/**
 * The countdown label for a `timer_record` progress report.
 *
 * The two phases read differently on purpose. Before it starts, the
 * only question is when; once it is capturing, the only question is how
 * much longer — and "recording" has to be unmistakable, because the
 * whole feature exists for takes nobody is watching.
 *
 * A schedule with only a start delay has no end to count down to, so
 * `remaining_sec` is absent once recording and the label says so
 * rather than showing a blank.
 */
export function timerLabel(p: {
  recording?: boolean;
  remaining_sec?: number;
}): string {
  const left = p.remaining_sec;
  if (!p.recording) {
    return left === undefined
      ? "Waiting to record…"
      : `Recording starts in ${formatSeconds(left)}`;
  }
  return left === undefined
    ? "Recording… (until you stop it)"
    : `Recording — ${formatSeconds(left)} left`;
}

/**
 * Seconds as something a person reads at a glance.
 *
 * Whole seconds below a minute; `m:ss` above. Rounded up, so a timer
 * never shows "0s" while it is still going.
 */
export function formatSeconds(sec: number): string {
  const s = Math.max(0, Math.ceil(sec));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  return `${m}:${String(s % 60).padStart(2, "0")}`;
}
