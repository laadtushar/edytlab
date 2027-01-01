// @vitest-environment node
/**
 * A failed recording has to reach the user (#248).
 *
 * `handleStartRecording` and `handleStopRecording` were the only two
 * handlers in `App.tsx` that caught to `console.error` instead of the
 * error banner — the app's single error surface. The `console.error`
 * sits inside a `try/catch`, so no global handler sees it either, and a
 * packaged desktop build has no console to read.
 *
 * So on a machine with no input device (or permission denied, or the
 * device busy) pressing Record did *nothing at all*: no state change,
 * no banner, nothing to distinguish it from a broken button.
 *
 * The stop path failed worse. It set `isRecording = false` before
 * returning, so the button flipped back to "Record" exactly as it does
 * after a good take — while the audio was gone.
 */

import { describe, expect, it, vi } from "vitest";

import {
  nextRecordingName,
  scheduledTake,
  startTake,
  stopTake,
  takeWarning,
} from "../lib/recording";

describe("starting a take", () => {
  it("reports recording when the device opens", async () => {
    const outcome = await startTake(async () => "ok");
    expect(outcome).toEqual({ kind: "recording" });
  });

  it("returns a message instead of failing silently", async () => {
    const outcome = await startTake(async () => {
      throw new Error("no input device");
    });

    expect(outcome.kind).toBe("failed");
    // The device error has to survive into the message, or the banner
    // says "recording failed" and the user still cannot act.
    expect(outcome.kind === "failed" && outcome.message).toMatch(
      /no input device/,
    );
  });
});

describe("stopping a take", () => {
  it("reports the loaded node on success", async () => {
    const outcome = await stopTake(
      async () => ({ path: "/tmp/take.wav" }),
      async () => ({ last_node_id: "abc123" }),
    );

    expect(outcome).toEqual({
      kind: "loaded",
      path: "/tmp/take.wav",
      nodeId: "abc123",
    });
  });

  /**
   * The take is genuinely gone here, and the message says so. This is
   * the case that used to look identical to a successful stop.
   */
  it("says the take was lost when the write fails", async () => {
    const load = vi.fn();
    const outcome = await stopTake(async () => {
      throw new Error("disk full");
    }, load);

    expect(outcome.kind).toBe("saveFailed");
    expect(outcome.kind === "saveFailed" && outcome.message).toMatch(/lost/i);
    expect(outcome.kind === "saveFailed" && outcome.message).toMatch(
      /disk full/,
    );
    expect(load, "nothing to import when nothing was written").not.toHaveBeenCalled();
  });

  it("does not call a take lost when the backend says where it is kept", async () => {
    const outcome = await stopTake(async () => {
      throw new Error(
        "could not save the take in the project (disk full); it is kept at /tmp/x/take.wav",
      );
    }, vi.fn());

    expect(outcome.kind).toBe("saveFailed");
    const message = outcome.kind === "saveFailed" ? outcome.message : "";
    expect(message).not.toMatch(/lost/i);
    expect(message).toMatch(/kept at \/tmp\/x\/take\.wav/);
  });

  /**
   * The distinction worth having: the WAV exists, so telling the user
   * where it is beats telling them it was lost. Reporting both failures
   * identically would throw away a recoverable take.
   */
  it("names the file when it was saved but could not be imported", async () => {
    const outcome = await stopTake(
      async () => ({ path: "/tmp/take.wav" }),
      async () => {
        throw new Error("decode failed");
      },
    );

    expect(outcome.kind).toBe("loadFailed");
    expect(outcome.kind === "loadFailed" && outcome.path).toBe("/tmp/take.wav");
    expect(outcome.kind === "loadFailed" && outcome.message).toMatch(
      /\/tmp\/take\.wav/,
    );
    expect(
      outcome.kind === "loadFailed" && outcome.message,
      "the take is on disk, so it must not be described as lost",
    ).not.toMatch(/lost/i);
  });
});

describe("naming a recorded track (#1201)", () => {
  it("starts at Recording 1", () => {
    expect(nextRecordingName([])).toBe("Recording 1");
    expect(nextRecordingName([{ name: "vocals" }])).toBe("Recording 1");
  });

  it("goes one past the highest, not the count", () => {
    const tracks = [{ name: "Recording 1" }, { name: "Recording 4" }, { name: "drums" }];
    expect(nextRecordingName(tracks)).toBe("Recording 5");
  });

  it("ignores names that only start like one", () => {
    const tracks = [{ name: "Recording 3 (copy)" }, { name: "Recording x" }];
    expect(nextRecordingName(tracks)).toBe("Recording 1");
  });
});

describe("a scheduled take that was cancelled (#1201)", () => {
  const load = vi.fn(async () => ({ last_node_id: "n1" }));

  it("loads what was already recorded", async () => {
    load.mockClear();
    const record = async () => ({ cancelled: true, path: "/p/take.wav" });
    const outcome = await scheduledTake(record, load);
    expect(load).toHaveBeenCalledWith(["/p/take.wav"]);
    expect(outcome).toEqual({ kind: "loaded", path: "/p/take.wav", nodeId: "n1" });
  });

  it("is only a cancel when nothing was recorded", async () => {
    load.mockClear();
    const outcome = await scheduledTake(async () => ({ cancelled: true, path: null }), load);
    expect(load).not.toHaveBeenCalled();
    expect(outcome).toEqual({ kind: "cancelled" });
  });

  it("says so when what was recorded could not be saved", async () => {
    load.mockClear();
    const record = async () => ({ cancelled: true, path: null, error: "disk full" });
    const outcome = await scheduledTake(record, load);
    expect(load).not.toHaveBeenCalled();
    expect(outcome.kind).toBe("failed");
    expect(outcome.kind === "failed" && outcome.message).toContain("disk full");
  });
});

describe("a take with audio missing (#1203)", () => {
  const load = vi.fn(async () => ({ last_node_id: "n1" }));

  it("says nothing about a good take", () => {
    expect(takeWarning({ lost_sec: 0, device_error: false })).toBeUndefined();
    expect(takeWarning({})).toBeUndefined();
  });

  it("names how much was lost", () => {
    expect(takeWarning({ lost_sec: 1.25 })).toContain("1.3 s");
    expect(takeWarning({ lost_sec: 0.02 })).toContain("less than 0.1 s");
  });

  it("names a take that reached the file size limit", () => {
    expect(takeWarning({ too_long: true })).toContain("longest a recording file can hold");
  });

  it("names a device error", () => {
    expect(takeWarning({ device_error: true })).toContain("microphone reported an error");
  });

  it("says how much the system dropped and where (#1422)", () => {
    const w = takeWarning({ dropped_sec: 0.0136, dropouts: 0, trouble_at_sec: 15.6 });
    expect(w).toContain("about 14 ms of audio never reached edytlab from 0:15 in");
    expect(w).toContain("too busy");
    expect(w).not.toContain("unplugged");
    expect(takeWarning({ dropped_sec: 0.0001 })).toContain("about 1 ms");
    // A machine that slept mid-take.
    expect(takeWarning({ dropped_sec: 612.34, trouble_at_sec: 3725 })).toContain(
      "about 612.3 s of audio never reached edytlab from 62:05 in",
    );
  });

  it("names reported dropouts as dropouts, not as an unplugged microphone", () => {
    expect(takeWarning({ dropouts: 1, trouble_at_sec: 75 })).toContain(
      "the system reported a dropout from 1:15 in",
    );
    expect(takeWarning({ dropouts: 3 })).toContain("the system reported 3 dropouts (");
    expect(takeWarning({ dropouts: 3 })).not.toContain("microphone reported an error");
  });

  it("says nothing when the system dropped nothing", () => {
    expect(
      takeWarning({ lost_sec: 0, dropped_sec: 0, dropouts: 0, trouble_at_sec: null, device_error: false }),
    ).toBeUndefined();
  });

  it("is loaded and warned about on Stop", async () => {
    load.mockClear();
    const stop = async () => ({ path: "/p/take.wav", lost_sec: 2, device_error: false });
    const outcome = await stopTake(stop, load);
    expect(load).toHaveBeenCalledWith(["/p/take.wav"]);
    expect(outcome.kind).toBe("loaded");
    expect(outcome.kind === "loaded" && outcome.warning).toContain("2.0 s");
  });

  it("is loaded and warned about from a timer", async () => {
    load.mockClear();
    const record = async () => ({ cancelled: false, path: "/p/take.wav", lost_sec: 0.5 });
    const outcome = await scheduledTake(record, load);
    expect(outcome.kind === "loaded" && outcome.warning).toContain("0.5 s");
  });
});

describe("App delegates to these outcomes", () => {
  /**
   * The functions are only worth testing if the app runs them, and the
   * regression they guard is precisely a handler reporting to the
   * console instead. `App.tsx` mounts a Tauri surface a unit test
   * cannot render (#273), so this asserts the delegation.
   */
  it("uses startTake and stopTake, and no longer logs to the console", async () => {
    const { readFileSync } = await import("node:fs");
    const { join } = await import("node:path");
    const app = readFileSync(join(process.cwd(), "src", "App.tsx"), "utf8");

    expect(app.trim().length, "App.tsx read as empty").toBeGreaterThan(0);
    expect(/startTake\(/.test(app)).toBe(true);
    expect(/stopTake\(/.test(app)).toBe(true);
    expect(
      /console\.error\("start_recording/.test(app) ||
        /console\.error\("stop_recording/.test(app),
      "a recording failure is being reported to a console the user cannot see",
    ).toBe(false);
  });
});
