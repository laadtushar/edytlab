/**
 * useSessionHead keeps the path the user took beside the head (#398).
 *
 * Undo and redo ask `peekUndo` / `peekRedo`, which read a ref the reducer
 * writes synchronously. These tests drive the hook the way the app does
 * and assert through the peeks and `act`, never on a render React may not
 * have drawn yet: they must hold when the scheduler is late.
 */

import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const bridge = vi.hoisted(() => ({
  nodeCreated: [] as ((nodeId: string) => void)[],
  getSessionHead: vi.fn(),
  getHeadTrail: vi.fn(),
}));

vi.mock("../lib/tauri-bridge", async () => ({
  getSessionHead: bridge.getSessionHead,
  ...(await import("./sessionBridge")).sessionBridgeCommon(bridge),
  getHeadTrail: bridge.getHeadTrail,
}));

import { useSessionHead } from "../hooks/useSessionHead";
import { onNodeCreated } from "../lib/tauri-bridge";
import { held } from "./held";

/** Mount the hook on a project whose head is "A", once that head has arrived. */
async function mountOnA() {
  const hook = renderHook(() => useSessionHead());
  await waitFor(() => expect(hook.result.current.peekUndo()).not.toBeNull());
  return hook;
}

beforeEach(() => {
  bridge.nodeCreated = [];
  bridge.getSessionHead.mockReset().mockResolvedValue("A");
  bridge.getHeadTrail.mockReset().mockResolvedValue({ head: null, trail: [], redo: [] });
});

describe("useSessionHead: the path taken", () => {
  it("adopts a head read when only the saved trail was restored while it waited", async () => {
    const saved = held<{ head: string; trail: string[]; redo: string[] }>();
    bridge.getHeadTrail.mockReturnValueOnce(saved.promise);
    const { result } = await mountOnA();
    const read = held<string>();
    bridge.getSessionHead.mockReturnValueOnce(read.promise);
    const pending = result.current.reconcileHead();
    await saved.resolve({ head: "A", trail: ["X"], redo: [] });
    expect(result.current.peekUndo()).toEqual({ from: "A", to: "X" });
    await read.resolve("B");
    expect(await pending).toBe("B");
    expect(result.current.peekUndo()).toEqual({ from: "B", to: "A" });
  });

  it("rejects a head read after a same-head project reset", async () => {
    const { result } = await mountOnA();
    const read = held<string>();
    bridge.getSessionHead.mockReturnValueOnce(read.promise);
    const pending = result.current.reconcileHead();
    act(() => result.current.resetHead("A"));
    await read.resolve("B");
    expect(await pending).toBeNull();
    expect(result.current.peekUndo()).toEqual({ from: "A", to: null });
  });

  it("rejects a head read after moving away and back to the same head", async () => {
    const { result } = await mountOnA();
    const read = held<string>();
    bridge.getSessionHead.mockReturnValueOnce(read.promise);
    const pending = result.current.reconcileHead();
    act(() => {
      result.current.setHeadLocal("C");
      result.current.setHeadLocal("A");
    });
    await read.resolve("B");
    expect(await pending).toBeNull();
    expect(result.current.peekUndo()).toEqual({ from: "A", to: "C" });
  });
  it("does not adopt a head read overtaken by an agent event", async () => {
    const { result } = await mountOnA();
    const read = held<string>();
    bridge.getSessionHead.mockReturnValueOnce(read.promise);
    const pending = result.current.reconcileHead();
    act(() => bridge.nodeCreated.forEach((callback) => callback("C")));
    await read.resolve("B");
    expect(await pending).toBeNull();
    expect(result.current.peekUndo()).toEqual({ from: "C", to: "A" });
  });
  it("sees a move the moment it is made, before React renders it", async () => {
    const { result } = await mountOnA();
    expect(result.current.peekUndo()).toEqual({ from: "A", to: null });

    // One `act`: nothing has rendered between the move and the peek. A
    // handler that closed over the last render would still say "A".
    act(() => {
      result.current.setHeadLocal("B");
      expect(result.current.peekUndo()).toEqual({ from: "B", to: "A" });
    });
  });

  it("answers from the latest state through a function taken from an old render", async () => {
    const { result } = await mountOnA();
    const { peekUndo, setHeadLocal } = result.current;

    act(() => setHeadLocal("B"));
    act(() => setHeadLocal("C"));

    expect(peekUndo()).toEqual({ from: "C", to: "B" });
  });

  it("has nothing to undo or redo with no head", async () => {
    bridge.getSessionHead.mockRejectedValue("No project is open. Open a project first.");
    const { result } = renderHook(() => useSessionHead());
    // Let the refused read land, then ask.
    await act(async () => {
      await Promise.allSettled(bridge.getSessionHead.mock.results.map((r) => r.value));
    });
    expect(result.current.peekUndo()).toBeNull();
    expect(result.current.peekRedo()).toBeNull();
  });

  it("mute, unmute: undo retraces the steps, then asks the node for its parent", async () => {
    const { result } = await mountOnA();
    act(() => result.current.setHeadLocal("M")); // mute
    act(() => result.current.setHeadLocal("A")); // unmute: the node it started on

    expect(result.current.peekUndo()).toEqual({ from: "A", to: "M" });
    act(() => result.current.stepBack("A", "M"));
    expect(result.current.peekUndo()).toEqual({ from: "M", to: "A" });
    act(() => result.current.stepBack("M", "A"));
    // The trail is spent: `to` is null and the app reads the parent.
    expect(result.current.peekUndo()).toEqual({ from: "A", to: null });
  });

  it("undo arms redo, and redo walks back the way undo came", async () => {
    const { result } = await mountOnA();
    act(() => result.current.setHeadLocal("B"));
    expect(result.current.peekRedo()).toBeNull();

    act(() => result.current.stepBack("B", "A"));
    expect(result.current.peekRedo()).toEqual({ from: "A", to: "B" });

    act(() => result.current.stepForward("A", "B"));
    expect(result.current.peekRedo()).toBeNull();
    expect(result.current.peekUndo()).toEqual({ from: "B", to: "A" });
  });

  it("an edit after an undo leaves nothing to redo", async () => {
    const { result } = await mountOnA();
    act(() => result.current.setHeadLocal("B"));
    act(() => result.current.stepBack("B", "A"));
    expect(result.current.peekRedo()).not.toBeNull();

    act(() => result.current.setHeadLocal("C")); // a UI edit
    expect(result.current.peekRedo()).toBeNull();
    expect(result.current.peekUndo()).toEqual({ from: "C", to: "A" });
  });

  it("an agent node after an undo leaves nothing to redo either", async () => {
    const { result } = await mountOnA();
    await waitFor(() => expect(bridge.nodeCreated).toHaveLength(1));
    act(() => result.current.setHeadLocal("B"));
    act(() => result.current.stepBack("B", "A"));
    expect(result.current.peekRedo()).toEqual({ from: "A", to: "B" });

    act(() => bridge.nodeCreated[0]("C"));
    expect(result.current.peekRedo()).toBeNull();
    expect(result.current.peekUndo()).toEqual({ from: "C", to: "A" });
  });

  it("resetHead forgets the old project's path and redo list", async () => {
    const { result } = await mountOnA();
    act(() => result.current.setHeadLocal("B"));
    act(() => result.current.setHeadLocal("C"));
    act(() => result.current.stepBack("C", "B"));
    expect(result.current.peekRedo()).not.toBeNull();

    act(() => result.current.resetHead("X"));
    expect(result.current.peekUndo()).toEqual({ from: "X", to: null });
    expect(result.current.peekRedo()).toBeNull();

    // A project with nothing in it has no head to undo from.
    act(() => result.current.resetHead(null));
    expect(result.current.peekUndo()).toBeNull();
  });

  // `App` opens a project as a turn in the line and calls `resetHead` (the
  // test above). A method here that opened one in the line would deadlock
  // when called from inside a turn (#498).
  it("does not open projects itself", async () => {
    const { result } = await mountOnA();
    expect(result.current).not.toHaveProperty("openProject");
  });

  it("exposes the trail and head for the graph to draw", async () => {
    const { result } = await mountOnA();
    act(() => result.current.setHeadLocal("B"));
    act(() => result.current.setHeadLocal("A"));

    await waitFor(() => expect(result.current.head).toBe("A"));
    expect(result.current.trail).toEqual(["A", "B"]);
  });
});

describe("useSessionHead: listening and rendering", () => {
  it("detaches a listener that arrives after it has unmounted", async () => {
    const listening = held<() => void>();
    const unlisten = vi.fn();
    vi.mocked(onNodeCreated).mockReturnValueOnce(listening.promise);
    const { unmount } = renderHook(() => useSessionHead());

    unmount();
    expect(unlisten).not.toHaveBeenCalled();
    await listening.resolve(unlisten);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("still reads the head when the event bridge cannot be reached", async () => {
    vi.mocked(onNodeCreated).mockReturnValueOnce(Promise.reject(new Error("no event bridge")));
    const { result } = renderHook(() => useSessionHead());
    await waitFor(() => expect(result.current.head).toBe("A"));
  });

  it("has nothing to render with no head", async () => {
    bridge.getSessionHead.mockReset().mockRejectedValue("No project is open. Open a project first.");
    const { result } = renderHook(() => useSessionHead());
    await act(async () => {
      await Promise.resolve();
    });
    await expect(result.current.renderHead()).rejects.toThrow("no node to render");
  });
});
