/**
 * What a long tool is doing, and the way to stop it (#169 §1).
 *
 * A tool call is one round trip: it returns when it is finished. A
 * twelve-file batch is therefore an unexplained pause of unknown
 * length, which is indistinguishable from a hang. This is the strip
 * that makes the difference visible.
 *
 * Cancel stops *between* files, never inside one, so a stopped batch
 * leaves projects that either ran the whole chain or were never
 * started — never one whose history ends halfway through.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import { usePresence } from "../hooks/usePresence";

import {
  cancelLongRunningTool,
  cancelPunchRecord,
  cancelTimerRecord,
  onToolProgress,
  type ToolProgress,
} from "../lib/tauri-bridge";
import { punchProgressText } from "../lib/punch";
import { timerLabel } from "../lib/recording";

/**
 * The kinds that are actually progress (#252).
 *
 * `progress::report` is one channel and everything on it landed here
 * unfiltered — including `select_region`'s selection report, which
 * carries no `total`, no `index`, no `file` and no `done`. That
 * rendered a 0%-filled strip reading "1 of " with a blank filename,
 * pinned above the timeline until some *unrelated* long-running tool
 * happened to emit `done`. In an ordinary editing session: indefinitely.
 *
 * An allow-list rather than a deny-list, so a new report kind has to opt
 * in rather than accidentally pinning a broken strip.
 */
const PROGRESS_KINDS = new Set([
  "batch_apply",
  "timer_record",
  // A punch-in (#203): a countdown like the timer's, with its own Cancel.
  "punch_record",
  "transcribe",
  "diarize",
  "separate_stems",
  // A tool waiting its turn for an edit slot on the hosted server
  // (#1340): "1 of 1" with the tool and how many edits are ahead.
  "edit",
]);

/**
 * One strip for each kind of job that is running, in the order they began.
 *
 * Jobs share the one channel but not a strip (#203): the agent's batch, a
 * transcription and a punch-in can run at once, and a single slot made the
 * strip show whichever reported last, so its Cancel could stop a job other
 * than the one on screen, and one job's `done` took down the strip of
 * another. Keyed by kind, each job's reports update its own strip, its
 * Cancel is its own, and its `done` closes only it. A `done` for a job with
 * no strip (a refusal that never reported) is nothing.
 */
export function ToolProgressBar() {
  // `null`: finished, and animating out.
  const [jobs, setJobs] = useState<Record<string, ToolProgress | null>>({});

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;

    void onToolProgress((p) => {
      if (!PROGRESS_KINDS.has(p.kind)) return;
      if (p.done) {
        // Clear on completion rather than leaving a finished bar up.
        // The result lands in the chat; this strip is only about the
        // wait.
        setJobs((j) => (j[p.kind] ? { ...j, [p.kind]: null } : j));
        return;
      }
      setJobs((j) => ({ ...j, [p.kind]: p }));
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const forget = useCallback((kind: string) => {
    setJobs((j) => {
      if (j[kind] !== null) return j;
      const { [kind]: _gone, ...rest } = j;
      return rest;
    });
  }, []);

  return (
    <>
      {Object.entries(jobs).map(([kind, progress]) => (
        <ProgressStrip key={kind} kind={kind} progress={progress} onGone={forget} />
      ))}
    </>
  );
}

function ProgressStrip({
  kind,
  progress,
  onGone,
}: {
  kind: string;
  progress: ToolProgress | null;
  onGone: (kind: string) => void;
}) {
  const [cancelling, setCancelling] = useState(false);

  // The strip has to survive its own `progress` going null, or there
  // is nothing left to animate out (#236). `last` keeps the final
  // frame's contents on screen for the one --dur-2 the collapse takes;
  // without it the strip would shrink around empty text, which reads
  // as a glitch rather than as a thing finishing.
  const { mounted, leaving, onAnimationEnd } = usePresence(progress !== null);
  const last = useRef<ToolProgress | null>(null);
  if (progress) last.current = progress;

  useEffect(() => {
    if (progress !== null) return;
    setCancelling(false);
  }, [progress]);
  // Gone once the collapse is over, so the next job of this kind starts
  // from nothing.
  useEffect(() => {
    if (progress === null && !mounted) onGone(kind);
  }, [progress, mounted, kind, onGone]);

  const shown = progress ?? last.current;
  if (!mounted || !shown) return null;

  // Three shapes share this channel. `batch_apply` counts files and
  // `diarize` (#168) counts 10 s windows, then voiceprints, with the stage in
  // the `file` slot after the track or file. `transcribe` (#384) counts 30 s windows of one recording, with the track
  // or file in the `file` slot; both read "1 of 3". `timer_record` counts down
  // and sends no `total`, `index` or `file`. The rest of this comment is about
  // that one:
  // `timer_record` counts down seconds and sends no `total`, `index` or
  // `file` at all (#225 §4) — rendering it as a file count produced
  // "1 of undefined" over a blank name and an empty bar, which is the
  // #252 failure in a kind that had been allow-listed for it in
  // advance and never taught to the strip.
  // `punch_record` (#203) counts down like the timer: a phase and the
  // seconds left in it, and no file count.
  const isPunch = shown.kind === "punch_record";
  const isTimer = shown.kind === "timer_record" || isPunch;
  const done = shown.index ?? 0;
  const total = shown.total ?? 0;
  const pct = isTimer ? 0 : total > 0 ? (done / total) * 100 : 0;
  const name = shown.file?.split(/[/\\]/).pop() ?? "";
  const refused = shown.refused ?? 0;
  // Once the take has ended the punch is being placed, and a Cancel then
  // would be a promise nothing keeps (the backend checks once more before
  // it applies, but the strip does not offer it).
  const canCancel = !(isPunch && shown.phase === "applying");

  return (
    // The strip inserts itself above the timeline, so everything below
    // shifts down the moment a batch starts. `strip-in` animates the
    // height open so that shift is a movement to follow rather than a
    // relayout to re-read — which matters here more than anywhere else,
    // because this component exists specifically to cover a wait, and a
    // thing that covers a wait should not itself arrive as a jolt.
    <div
      className={leaving ? "strip-out" : "strip-in"}
      data-testid="tool-progress-shell"
      onAnimationEnd={onAnimationEnd}
    >
      <div
        data-testid="tool-progress"
        style={{
          display: "flex",
          alignItems: "center",
          gap: 10,
          padding: "6px 12px",
          borderBottom: "1px solid var(--border)",
          background: "var(--surface-elev)",
          fontSize: 12,
        }}
      >
        <span
          data-testid="tool-progress-count"
          style={{ fontFamily: "var(--font-mono)", color: "var(--text-dim)" }}
        >
          {/* One-based for reading: "1 of 3" while the first is running. */}
          {isPunch
            ? punchProgressText(shown)
            : isTimer
              ? timerLabel(shown)
              : `${done + 1} of ${total}`}
        </span>
        <span
          data-testid="tool-progress-file"
          style={{
            flex: 1,
            minWidth: 0,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            color: "var(--text)",
          }}
          title={shown.file}
        >
          {name}
        </span>
        {refused > 0 ? (
          <span
            data-testid="tool-progress-refused"
            style={{ color: "var(--warning)" }}
          >
            {refused} refused
          </span>
        ) : null}
        <div
          aria-hidden
          style={{
            width: 120,
            height: 3,
            borderRadius: 2,
            background: "var(--border)",
            overflow: "hidden",
          }}
        >
          <div
            data-testid="tool-progress-fill"
            style={{
              width: `${pct}%`,
              height: "100%",
              // The site's scroll-progress bar: the brand gradient.
              background: "var(--gradient-brand)",
              // Was a hard-coded 200ms/ease. Same timing, named — this
              // is the vocabulary's "something arriving", which is what
              // a bar advancing to a new position is.
              transition: "width var(--dur-2) var(--ease-out)",
            }}
          />
        </div>
        {canCancel ? (
        <button
          type="button"
          data-testid="tool-progress-cancel"
          disabled={cancelling}
          onClick={() => {
            setCancelling(true);
            // Reset when the call settles, not only on a `done` event
            // (#252). `cancel_long_running_tool` returns `Ok(())`
            // unconditionally, so the old `.catch` never fired — and if
            // no `done` followed, the button stayed on "Stopping…"
            // forever with no way back.
            //
            // A punch-in and a timed take each have a Cancel of their own,
            // as a latency measurement does: the batch's Cancel must neither
            // stop a take nor be swallowed by it (#203, #1455).
            const cancel = isPunch
              ? cancelPunchRecord
              : shown.kind === "timer_record"
                ? cancelTimerRecord
                : cancelLongRunningTool;
            void cancel().finally(() => setCancelling(false));
          }}
          style={{
            fontSize: 11,
            padding: "2px 8px",
            borderRadius: 3,
            border: "1px solid var(--border)",
            background: "transparent",
            color: "var(--text-dim)",
            cursor: cancelling ? "default" : "pointer",
          }}
        >
          {/* The label changes because the stop is not instant — it lands
              at the end of the file in flight, or for a transcription at
              its next step. */}
          {cancelling ? "Stopping…" : "Cancel"}
        </button>
        ) : null}
      </div>
    </div>
  );
}
