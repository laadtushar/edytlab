/**
 * The browser records nothing on the server, so there is no take a crash
 * cut off to offer back, and the server refuses `interrupted_takes` (501).
 * The web does not ask: each request spends the person's allowance (#1349).
 */

import { renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("../lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/transport")>()),
  transportKind: "http",
}));
vi.mock("../lib/tauri-bridge", () => ({
  interruptedTakes: vi.fn().mockResolvedValue([]),
  resolveInterruptedTake: vi.fn(),
}));

import { useInterruptedTakes } from "../hooks/useInterruptedTakes";
import { interruptedTakes } from "../lib/tauri-bridge";

describe("the browser build", () => {
  it("never asks the server for takes a crash cut off", async () => {
    const { result, rerender } = renderHook(({ opens }) => useInterruptedTakes(opens, vi.fn(), vi.fn()), {
      initialProps: { opens: 0 },
    });
    rerender({ opens: 1 });
    await new Promise((r) => setTimeout(r, 0));
    expect(interruptedTakes).not.toHaveBeenCalled();
    expect(result.current.takes).toEqual([]);
  });
});
