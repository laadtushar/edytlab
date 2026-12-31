// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { addInterruptedTake, interruptedTakeMessage, type InterruptedTake } from "../lib/interruptedTakes";

const take: InterruptedTake = {
  file: ".take-abc.wav.part",
  duration_sec: 83.2,
  sample_rate: 48000,
  channels: 1,
  stopped_at_ms: Date.UTC(2026, 11, 22, 7, 40),
};

describe("the offer of a take a crash cut off (#1240)", () => {
  it("says how long it is and when it stopped, and how many more wait", () => {
    const one = interruptedTakeMessage(take, 0);
    expect(one).toContain("1:24");
    expect(one).toContain("2026");
    expect(one).not.toContain("waiting");
    expect(interruptedTakeMessage(take, 1)).toContain("One more is waiting.");
    expect(interruptedTakeMessage(take, 3)).toContain("3 more are waiting.");
  });

  it("puts the take in place, then loads the file the backend answered", async () => {
    const resolve = vi.fn(async () => ({ path: "/p/.audiograph/clipboard/abc.wav" }));
    const load = vi.fn(async () => ({ last_node_id: null }));
    expect(await addInterruptedTake(take.file, resolve, load)).toEqual({
      kind: "added",
      path: "/p/.audiograph/clipboard/abc.wav",
    });
    expect(resolve).toHaveBeenCalledWith(take.file);
    expect(load).toHaveBeenCalledWith(["/p/.audiograph/clipboard/abc.wav"]);
  });

  it("offers it again when it could not be put in place, and loads nothing", async () => {
    const load = vi.fn();
    const outcome = await addInterruptedTake(
      take.file,
      async () => {
        throw "disk full";
      },
      load,
    );
    expect(outcome).toMatchObject({ kind: "failed", offeredAgain: true });
    expect(outcome.kind === "failed" && outcome.message).toContain("disk full");
    expect(load).not.toHaveBeenCalled();
  });

  it("names where it was saved when the session could not take it", async () => {
    const outcome = await addInterruptedTake(
      take.file,
      async () => ({ path: "/p/abc.wav" }),
      async () => {
        throw "no session";
      },
    );
    expect(outcome).toMatchObject({ kind: "loadFailed", offeredAgain: false, path: "/p/abc.wav" });
    expect(outcome.kind === "loadFailed" && outcome.message).toContain("/p/abc.wav");
  });
});

describe("a take added while another project opened", () => {
  it("is not loaded into the project that is open now, and says where it is", async () => {
    const load = vi.fn();
    const outcome = await addInterruptedTake(
      take.file,
      async () => ({ path: "/old/abc.wav" }),
      load,
      () => false,
    );
    expect(load).not.toHaveBeenCalled();
    expect(outcome).toMatchObject({ kind: "loadFailed", path: "/old/abc.wav" });
    expect(outcome.kind === "loadFailed" && outcome.message).toContain("Open that project");
  });
});
