import { ErrorBanner } from "./ErrorBanner";
import { interruptedTakeMessage, type InterruptedTake } from "../lib/interruptedTakes";

/**
 * The offer of a take a crash cut off (#1240): the oldest one, with "Add to
 * project", "Discard" and a dismiss that leaves it for the next open.
 */
export function InterruptedTakeNotice({
  takes,
  busy,
  onAdd,
  onDiscard,
  onLater,
}: {
  takes: readonly InterruptedTake[];
  busy: boolean;
  onAdd: (file: string) => void;
  onDiscard: (file: string) => void;
  onLater: () => void;
}) {
  const take = takes[0];
  if (!take) return null;
  return (
    <ErrorBanner
      tone="warning"
      testId="interrupted-take"
      message={
        <span>
          {interruptedTakeMessage(take, takes.length - 1)}{" "}
          <button
            type="button"
            disabled={busy}
            onClick={() => onDiscard(take.file)}
            className="underline text-[var(--text-dim)] hover:text-[var(--text)] disabled:opacity-50"
          >
            Discard
          </button>
        </span>
      }
      action={{ label: "Add to project", onClick: () => !busy && onAdd(take.file) }}
      dismissLabel="Decide next time the project opens"
      onDismiss={onLater}
    />
  );
}
