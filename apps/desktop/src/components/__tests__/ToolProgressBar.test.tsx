/**
 * The progress strip (#169 §1).
 *
 * The point of it is that a long batch stops being indistinguishable
 * from a hang, so the tests are about what a waiting user can see and
 * do — not about the component's internals.
 */

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const handlers: Array<(p: unknown) => void> = [];
const cancel = vi.fn(() => Promise.resolve());
const cancelPunch = vi.fn(() => Promise.resolve());
const cancelTimer = vi.fn(() => Promise.resolve());

vi.mock("../../lib/tauri-bridge", () => ({
  onToolProgress: (cb: (p: unknown) => void) => {
    handlers.push(cb);
    return Promise.resolve(() => undefined);
  },
  cancelLongRunningTool: () => cancel(),
  cancelPunchRecord: () => cancelPunch(),
  cancelTimerRecord: () => cancelTimer(),
}));

import { LEAVE_MS } from "../../hooks/usePresence";
import { ToolProgressBar } from "../ToolProgressBar";

function emit(p: Record<string, unknown>) {
  handlers.forEach((h) => h(p));
}

const RUNNING = {
  kind: "batch_apply",
  index: 1,
  total: 3,
  file: "/takes/episode-two.wav",
  succeeded: 1,
  refused: 0,
};

describe("the tool progress strip", () => {
  beforeEach(() => {
    handlers.length = 0;
    cancel.mockClear();
    cancelPunch.mockClear();
    cancelTimer.mockClear();
  });

  /** Nothing running, nothing shown — it must not be permanent chrome. */
  it("is invisible until something is running", () => {
    render(<ToolProgressBar />);
    expect(screen.queryByTestId("tool-progress")).toBeNull();
  });

  it("says which file, and how far along", async () => {
    render(<ToolProgressBar />);
    emit(RUNNING);
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    // One-based: the second of three is running, so it reads "2 of 3".
    expect(screen.getByText("2 of 3")).toBeTruthy();
    expect(screen.getByTestId("tool-progress-file").textContent).toBe("episode-two.wav");
  });

  it("shows refusals as they happen, not only in the final report", async () => {
    render(<ToolProgressBar />);
    emit({ ...RUNNING, refused: 2 });
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-refused").textContent).toBe("2 refused"),
    );
  });

  it("clears itself when the run finishes", async () => {
    render(<ToolProgressBar />);
    emit(RUNNING);
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    emit({ kind: "batch_apply", done: true, total: 3, succeeded: 3, refused: 0 });
    await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull());
  });

  /**
   * The strip collapses rather than snapping away (#236).
   *
   * "Clears itself when the run finishes" above also passes against
   * the old synchronous unmount — it only waits for the element to be
   * gone eventually, which it is either way. This is the assertion
   * that separates them: at the moment the batch ends the shell must
   * still be mounted, carrying `strip-out`.
   *
   * It matters more here than on the overlays. A batch ending used to
   * snap the timeline upward under the pointer — the same relayout
   * `strip-in` was added to smooth, in the direction nobody animated.
   */
  it("collapses on leave instead of snapping the timeline up", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    expect(screen.getByTestId("tool-progress-shell").className).toBe("strip-in");

    emit({ kind: "batch_apply", done: true, total: 3, succeeded: 3, refused: 0 });

    // Still there, and now on its way out.
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-shell").className).toBe("strip-out"),
    );

    // And still showing the last thing it was doing. Without the
    // retained progress the strip would shrink around empty text,
    // which reads as a glitch rather than as a thing finishing.
    expect(screen.getByTestId("tool-progress-file").textContent).toBe(
      "episode-two.wav",
    );
  });

  /**
   * And the collapse ends. A hold with no release would pin the strip
   * above the timeline forever — worse than the snap it replaces.
   */
  it("unmounts once the collapse is over", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    emit({ kind: "batch_apply", done: true, total: 3, succeeded: 3, refused: 0 });
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-shell").className).toBe("strip-out"),
    );

    await waitFor(
      () => expect(screen.queryByTestId("tool-progress-shell")).toBeNull(),
      { timeout: LEAVE_MS * 6 },
    );
  });

  // ---- A transcription is on this channel too (#384) ---------------------
  //
  // `transcribe` reports one event per 30 s window of the recording, with the
  // track ("track 1") or the file's name where a batch has its file, and
  // closes with `done`. The strip is an allow-list (#252), so a kind that
  // is not in it would be a transcription with no strip at all.

  it("shows a transcription: which track, and which window of how many", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "transcribe", index: 0, total: 3, file: "track 1" });
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    expect(screen.getByText("1 of 3")).toBeTruthy();
    expect(screen.getByTestId("tool-progress-file").textContent).toBe("track 1");

    // It moves on, and the total may grow.
    emit({ kind: "transcribe", index: 1, total: 4, file: "track 1" });
    await waitFor(() => expect(screen.getByText("2 of 4")).toBeTruthy());
    expect(screen.queryByTestId("tool-progress-refused")).toBeNull();
  });

  it("clears when a transcription finishes or is cancelled", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    for (const done of [
      { kind: "transcribe", done: true, cancelled: false, total: 2, file: "track 1" },
      { kind: "transcribe", done: true, cancelled: true, total: 2, file: "track 1" },
    ]) {
      emit({ kind: "transcribe", index: 0, total: 2, file: "track 1" });
      await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
      emit(done);
      await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull(), {
        timeout: LEAVE_MS * 6,
      });
    }
  });

  it("shows a speaker diarization with its stage after the track", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "diarize", index: 4, total: 60, file: "track 2 (finding speech)" });
    await waitFor(() => expect(screen.getByText("5 of 60")).toBeTruthy());
    expect(screen.getByTestId("tool-progress-file").textContent).toBe(
      "track 2 (finding speech)",
    );
    emit({ kind: "diarize", done: true, cancelled: false, total: 60, file: "track 2" });
    await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull(), {
      timeout: LEAVE_MS * 6,
    });
  });

  it("shows a stem separation by segment and clears when it ends or is cancelled", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    for (const cancelled of [false, true]) {
      emit({ kind: "separate_stems", index: 2, total: 53, file: "track 1" });
      await waitFor(() => expect(screen.getByText("3 of 53")).toBeTruthy());
      expect(screen.getByTestId("tool-progress-file").textContent).toBe("track 1");
      emit({ kind: "separate_stems", done: true, cancelled, total: 53, file: "track 1" });
      await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull(), {
        timeout: LEAVE_MS * 6,
      });
    }
  });

  /** On the hosted server a tool waits its turn for an edit slot (#1340). */
  it("shows a tool waiting its turn on the server and clears when its turn comes", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    const file = "time_stretch (waiting for 2 other edit(s) to finish)";
    emit({ kind: "edit", index: 0, total: 1, queued: 2, file });
    await waitFor(() => expect(screen.getByText("1 of 1")).toBeTruthy());
    expect(screen.getByTestId("tool-progress-file").textContent).toBe(file);
    emit({ kind: "edit", done: true, file: "time_stretch" });
    await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull(), {
      timeout: LEAVE_MS * 6,
    });
  });

  it("names a file by its file name, not its path", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "transcribe", index: 0, total: 1, file: "/Users/me/talks/interview.wav" });
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-file").textContent).toBe("interview.wav"),
    );
  });

  it("asks the backend to stop when cancelled", async () => {
    render(<ToolProgressBar />);
    emit(RUNNING);
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    fireEvent.click(screen.getByTestId("tool-progress-cancel"));
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  /**
   * The stop lands at the end of the file in flight, so the button has
   * to stop claiming to be clickable — otherwise the wait reads as the
   * click not having registered.
   */
  it("says it is stopping rather than looking unclicked", async () => {
    // Deferred, because that is what a real IPC round trip is. With an
    // instantly-resolving mock the transient state cannot be observed
    // at all — and the strip now un-latches when the call settles
    // (#252), so an instant resolve would race the assertion rather
    // than test it.
    let settle!: () => void;
    cancel.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          settle = resolve;
        }),
    );

    render(<ToolProgressBar />);
    emit(RUNNING);
    await waitFor(() => expect(screen.getByTestId("tool-progress")).toBeTruthy());
    const btn = screen.getByTestId("tool-progress-cancel") as HTMLButtonElement;
    fireEvent.click(btn);
    await waitFor(() => expect(btn.textContent).toBe("Stopping…"));
    expect(btn.disabled).toBe(true);

    // And it comes back when the call finishes, rather than latching.
    settle();
    await waitFor(() => expect(btn.disabled).toBe(false));
  });

  // ---- Not every report on this channel is progress (#252) ----------
  //
  // `progress::report` is one channel and everything on it landed here.
  // `select_region` reports the region it matched with no `total`, no
  // `index`, no `file` and no `done` — which rendered a 0%-filled strip
  // reading "1 of " with a blank filename, pinned above the timeline
  // until some *unrelated* long-running tool happened to emit `done`.

  it("ignores a selection report entirely", async () => {
    render(<ToolProgressBar />);
    // The listener registers through a promise. Emitting before it is
    // attached makes this pass for the wrong reason — which it did on
    // the first draft, and a mutation run caught.
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));

    emit({
      kind: "selection",
      start_sec: 12.5,
      end_sec: 18.25,
      matched: "where he talks about latency",
    });

    await new Promise((r) => setTimeout(r, 30));
    expect(
      screen.queryByTestId("tool-progress"),
      "a selection report is not progress and must not pin a strip",
    ).toBeNull();
  });

  it("does not let a selection report hide a running batch", async () => {
    render(<ToolProgressBar />);
    emit(RUNNING);
    await screen.findByTestId("tool-progress");

    emit({ kind: "selection", start_sec: 1, end_sec: 2 });

    // Still there, still showing the batch.
    expect(screen.getByTestId("tool-progress")).toBeInTheDocument();
  });

  /**
   * `cancel_long_running_tool` returns `Ok(())` unconditionally, so the
   * old `.catch` never fired. With no `done` to follow — the common
   * case, since nothing guarantees one — the button stayed disabled on
   * "Stopping…" with no way back.
   */
  it("un-latches Cancel when the call resolves", async () => {
    render(<ToolProgressBar />);
    emit(RUNNING);
    await screen.findByTestId("tool-progress");

    fireEvent.click(screen.getByTestId("tool-progress-cancel"));

    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-cancel")).not.toBeDisabled(),
    );
    expect(cancel).toHaveBeenCalledTimes(1);
  });
});

/**
 * `timer_record` was allow-listed in #252 and never taught to the
 * strip, which renders a file count. Its reports carry no `total`,
 * `index` or `file` at all — a countdown is not a count of files — so
 * arming a take would have shown "1 of undefined" over a blank name
 * and an empty bar: the very failure the allow-list was added to stop,
 * latent in a kind that was on it.
 *
 * It stayed latent because nothing could arm a take (#225 §4).
 */
describe("a scheduled take on the same channel", () => {
  const COUNTING_DOWN = {
    kind: "timer_record",
    recording: false,
    remaining_sec: 42,
  };

  it("cancels with the timer's own command, not the long tools'", async () => {
    cancel.mockClear();
    cancelTimer.mockClear();
    render(<ToolProgressBar />);
    emit(COUNTING_DOWN);
    fireEvent.click(await screen.findByTestId("tool-progress-cancel"));
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-cancel")).not.toBeDisabled(),
    );
    expect(cancelTimer).toHaveBeenCalledTimes(1);
    expect(cancel).not.toHaveBeenCalled();
  });

  it("shows the countdown, not a file count", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(COUNTING_DOWN);

    const count = await screen.findByTestId("tool-progress-count");
    expect(count.textContent).toMatch(/starts in/i);
    expect(count.textContent).not.toMatch(/undefined/);
    expect(count.textContent).not.toMatch(/\bof\b/);
  });

  it("says plainly when it is capturing", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "timer_record", recording: true, remaining_sec: 12 });

    const count = await screen.findByTestId("tool-progress-count");
    expect(count.textContent).toMatch(/recording/i);
  });

  it("leaves no filename where a timer has none", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(COUNTING_DOWN);

    await screen.findByTestId("tool-progress-count");
    expect(screen.getByTestId("tool-progress-file").textContent).toBe("");
  });

  it("still counts files for a batch", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);

    const count = await screen.findByTestId("tool-progress-count");
    expect(count.textContent).toBe("2 of 3");
  });
});

/**
 * A punch-in on the same channel (#203).
 *
 * It counts down like the timer, by phase, and sends no file count; and its
 * Cancel is its own command, not the batch's: the take has a performer in
 * the room, and a Cancel meant for the agent's batch must not throw it away
 * (nor the other way round).
 */
describe("a punch-in on the same channel", () => {
  beforeEach(() => {
    handlers.length = 0;
    cancel.mockClear();
    cancelPunch.mockClear();
    cancelTimer.mockClear();
  });

  it("shows the phase and the seconds left, not a file count", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "punch_record", phase: "preroll", remaining_sec: 1.4 });

    const count = await screen.findByTestId("tool-progress-count");
    expect(count.textContent).toBe("Lead-in — recording starts in 2s");
    expect(count.textContent).not.toMatch(/undefined|\bof\b/);
    expect(screen.getByTestId("tool-progress-file").textContent).toBe("");

    emit({ kind: "punch_record", phase: "recording", remaining_sec: 3 });
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-count").textContent).toBe(
        "Recording — 3s left",
      ),
    );
  });

  it("shows the monitor being prepared before the first phase", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "punch_record", phase: "preparing" });
    const count = await screen.findByTestId("tool-progress-count");
    expect(count.textContent).toBe("Preparing the monitor…");
  });

  it("cancels with its own command and leaves the batch's alone", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "punch_record", phase: "recording", remaining_sec: 3 });
    fireEvent.click(await screen.findByTestId("tool-progress-cancel"));

    await waitFor(() => expect(cancelPunch).toHaveBeenCalledTimes(1));
    expect(cancel).not.toHaveBeenCalled();
  });

  it("still cancels a batch with the batch's command", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    fireEvent.click(await screen.findByTestId("tool-progress-cancel"));

    await waitFor(() => expect(cancel).toHaveBeenCalledTimes(1));
    expect(cancelPunch).not.toHaveBeenCalled();
  });

  it("clears when the punch-in is done", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit({ kind: "punch_record", phase: "recording", remaining_sec: 3 });
    await screen.findByTestId("tool-progress");
    emit({ kind: "punch_record", done: true });
    await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull());
  });
});

/**
 * Jobs that run at once each keep a strip of their own (#203).
 *
 * The strip used to hold one slot: the agent's batch, a transcription and a
 * punch-in alternated in it, so the Cancel on screen could be for a job
 * other than the one it was drawn beside, and a `done` from one job took
 * down the strip of another.
 */
describe("jobs running at once", () => {
  beforeEach(() => {
    handlers.length = 0;
    cancel.mockClear();
    cancelPunch.mockClear();
    cancelTimer.mockClear();
  });

  const PUNCH = { kind: "punch_record", phase: "recording", remaining_sec: 4 };

  it("shows a strip for each, whichever reported last", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    emit(PUNCH);
    emit({ ...RUNNING, index: 2 });
    emit({ ...PUNCH, remaining_sec: 3 });

    await waitFor(() => expect(screen.getAllByTestId("tool-progress")).toHaveLength(2));
    const counts = screen.getAllByTestId("tool-progress-count").map((c) => c.textContent);
    expect(counts).toEqual(["3 of 3", "Recording — 3s left"]);
  });

  it("gives each strip its own Cancel", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    emit(PUNCH);
    await waitFor(() => expect(screen.getAllByTestId("tool-progress-cancel")).toHaveLength(2));
    const [batchCancel, punchCancel] = screen.getAllByTestId("tool-progress-cancel");

    fireEvent.click(punchCancel);
    await waitFor(() => expect(cancelPunch).toHaveBeenCalledTimes(1));
    expect(cancel).not.toHaveBeenCalled();

    fireEvent.click(batchCancel);
    await waitFor(() => expect(cancel).toHaveBeenCalledTimes(1));
    expect(cancelPunch).toHaveBeenCalledTimes(1);
  });

  it("closes only the strip whose job finished", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    emit(PUNCH);
    await waitFor(() => expect(screen.getAllByTestId("tool-progress")).toHaveLength(2));

    emit({ kind: "batch_apply", done: true });
    await waitFor(() => expect(screen.getAllByTestId("tool-progress")).toHaveLength(1));
    expect(screen.getByTestId("tool-progress-count").textContent).toBe("Recording — 4s left");

    emit({ kind: "punch_record", done: true });
    await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull());
  });

  it("ignores a done for a job that never reported", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(RUNNING);
    await screen.findByTestId("tool-progress");
    // A punch-in refused before it began sends nothing, but a done that did
    // arrive must not close the batch's strip.
    emit({ kind: "punch_record", done: true });
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.getAllByTestId("tool-progress")).toHaveLength(1);
    expect(screen.getByTestId("tool-progress-count").textContent).toBe("2 of 3");
  });

  it("starts a job's next run on a fresh strip", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(PUNCH);
    await screen.findByTestId("tool-progress");
    emit({ kind: "punch_record", done: true });
    await waitFor(() => expect(screen.queryByTestId("tool-progress")).toBeNull());
    emit({ ...PUNCH, remaining_sec: 9 });
    expect((await screen.findByTestId("tool-progress-count")).textContent).toBe(
      "Recording — 9s left",
    );
  });

  it("offers no Cancel once the take is being placed", async () => {
    render(<ToolProgressBar />);
    await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
    emit(PUNCH);
    await screen.findByTestId("tool-progress-cancel");
    emit({ kind: "punch_record", phase: "applying" });
    await waitFor(() =>
      expect(screen.getByTestId("tool-progress-count").textContent).toBe("Placing the take…"),
    );
    expect(screen.queryByTestId("tool-progress-cancel")).toBeNull();
  });
});
