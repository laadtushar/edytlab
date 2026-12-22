/**
 * Takes a crash interrupted (#1240).
 *
 * A recording streams its take into a staging file in the project as it
 * runs (#1203). When the app stops mid-take (a crash, a kill, a power cut)
 * that file stays, and the backend offers it back as the project opens
 * (`interrupted_takes`). Nothing removes it until the person has been
 * offered it: "Add to project" puts it in place and loads it as a track,
 * "Discard" deletes it, and dismissing the notice leaves it for the next
 * time the project opens.
 *
 * The outcome logic lives here so it can be tested without the window.
 */
import { formatSeconds } from "./recording";

/** What `interrupted_takes` answers for each take. */
export interface InterruptedTake {
  /** Its staging file's name, which `resolve_interrupted_take` takes. */
  file: string;
  duration_sec: number;
  sample_rate: number;
  channels: number;
  /** When it was last written (about when the app stopped), Unix ms. */
  stopped_at_ms: number;
}

/** What the notice says about `take`, with `more` takes waiting after it. */
export function interruptedTakeMessage(take: InterruptedTake, more: number): string {
  const when = new Date(take.stopped_at_ms).toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
  const after = more === 0 ? "" : more === 1 ? " One more is waiting." : ` ${more} more are waiting.`;
  return (
    `A recording was cut off when edytlab stopped unexpectedly ` +
    `(${formatSeconds(take.duration_sec)}, ${when}). Add it to the project?${after}`
  );
}

/** What adding an interrupted take came to. */
export type AddOutcome =
  | { kind: "added"; path: string }
  /** It stayed where it was and will be offered again. */
  | { kind: "failed"; message: string; offeredAgain: true }
  /** It is in the project, but the session could not take it as a track. */
  | { kind: "loadFailed"; path: string; message: string; offeredAgain: false };

/**
 * Put the interrupted take `file` in place (`resolve`) and load it as a
 * track (`load`), as a finished take is (`stopTake`). If another project
 * was opened meanwhile (`stillHere` is false), the take is not loaded into
 * it: it is in the project it was recorded in, and the message says where.
 */
export async function addInterruptedTake(
  file: string,
  resolve: (file: string) => Promise<{ path: string }>,
  load: (paths: string[]) => Promise<unknown>,
  stillHere: () => boolean = () => true,
): Promise<AddOutcome> {
  let path: string;
  try {
    ({ path } = await resolve(file));
  } catch (e) {
    return {
      kind: "failed",
      offeredAgain: true,
      message: `Could not recover the interrupted recording: ${String(e)}`,
    };
  }
  if (!stillHere()) {
    return {
      kind: "loadFailed",
      path,
      offeredAgain: false,
      message:
        `The interrupted recording was saved to ${path}, in the project that was open ` +
        `when you added it. Open that project to load it.`,
    };
  }
  try {
    await load([path]);
    return { kind: "added", path };
  } catch (e) {
    return {
      kind: "loadFailed",
      path,
      offeredAgain: false,
      message:
        `The interrupted recording was saved to ${path}, but could not be added to the ` +
        `session: ${String(e)}`,
    };
  }
}

/** The question asked before a take is deleted for good. */
export const DISCARD_QUESTION =
  "Discard the interrupted recording? It is deleted and cannot be recovered.";
