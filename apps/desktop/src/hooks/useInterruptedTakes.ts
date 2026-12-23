import { useCallback, useEffect, useRef, useState } from "react";
import { confirmAction } from "../lib/confirmAction";
import {
  addInterruptedTake,
  DISCARD_QUESTION,
  type InterruptedTake,
} from "../lib/interruptedTakes";
import { interruptedTakes, resolveInterruptedTake } from "../lib/tauri-bridge";
import { transportKind } from "../lib/transport";

/**
 * The takes a crash cut off in the open project, offered one at a time
 * (#1240).
 *
 * Asked again whenever `projectOpens` changes (at launch the backend has
 * already reopened the project). A failure to ask offers nothing: the takes
 * stay on disk and are asked about at the next open. Dismissing leaves
 * them all there for the next open too; only "Discard" deletes one.
 */
export function useInterruptedTakes(
  projectOpens: number,
  loadTake: (paths: string[]) => Promise<unknown>,
  onError: (message: string) => void,
) {
  const [takes, setTakes] = useState<InterruptedTake[]>([]);
  const [busy, setBusy] = useState(false);
  // Read when a click lands, not from the last render: a double click
  // must not add a take twice.
  const busyRef = useRef(false);
  const opensRef = useRef(projectOpens);

  useEffect(() => {
    opensRef.current = projectOpens;
    let cancelled = false;
    // The browser records nothing on the server, so it has no take a crash
    // cut off; the server refuses the read (501), and each request spends
    // the person's allowance (#1349).
    if (transportKind === "http") return;
    interruptedTakes()
      .then((found) => {
        if (!cancelled) setTakes(Array.isArray(found) ? found : []);
      })
      .catch(() => {
        if (!cancelled) setTakes([]);
      });
    return () => {
      cancelled = true;
    };
  }, [projectOpens]);

  const without = (file: string) => setTakes((cur) => cur.filter((t) => t.file !== file));

  const add = useCallback(
    async (file: string) => {
      if (busyRef.current) return;
      busyRef.current = true;
      setBusy(true);
      const opens = opensRef.current;
      try {
        const outcome = await addInterruptedTake(
          file,
          (f) => resolveInterruptedTake(f, "add"),
          loadTake,
          () => opensRef.current === opens,
        );
        if (outcome.kind === "added" || !outcome.offeredAgain) without(file);
        if (outcome.kind !== "added") onError(outcome.message);
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
    },
    [loadTake, onError],
  );

  const discard = useCallback(
    async (file: string) => {
      if (busyRef.current) return;
      if (!(await confirmAction(DISCARD_QUESTION))) return;
      if (busyRef.current) return;
      busyRef.current = true;
      setBusy(true);
      try {
        await resolveInterruptedTake(file, "discard");
        without(file);
      } catch (e) {
        onError(`Could not discard the interrupted recording: ${String(e)}`);
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
    },
    [onError],
  );

  const later = useCallback(() => setTakes([]), []);

  return { takes, busy, add, discard, later };
}
