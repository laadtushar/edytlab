// @vitest-environment node
/**
 * Loading files names each track after the file as the person chose it
 * (#1282). In the browser the picker hands over stored uploads, named by
 * the server, so the transport's `originalNames` supplies the names; on the
 * desktop the path is the file, and `batch_load` names the track itself.
 */

import { describe, expect, it, vi } from "vitest";

const { originalNames } = vi.hoisted(() => ({
  originalNames: vi.fn<(paths: readonly string[]) => (string | undefined)[] | undefined>(),
}));

vi.mock("../lib/transport", () => ({ transport: { originalNames } }));

/** The transport, answering path by path from `chosen`. */
function byPath(chosen: (path: string) => string | undefined) {
  originalNames.mockImplementation((paths) => paths.map(chosen));
}

import { MAX_TRACK_NAME_CHARS, trackNamesFor } from "../lib/file-open";

describe("trackNamesFor", () => {
  it("names each upload after its chosen file, without the extension", () => {
    const chosen: Record<string, string> = {
      "/u/1": "Lead vocal.wav",
      "/u/2": "take.2.flac",
      "/u/3": ".hidden",
    };
    byPath((path) => chosen[path]);
    expect(trackNamesFor(["/u/1", "/u/2", "/u/3"])).toEqual([
      "Lead vocal",
      "take.2",
      ".hidden",
    ]);
  });

  // batch_load refuses the whole load over a name longer than 120 code
  // points or holding a control character (#1264), so a file's name is fitted.
  it("fits a long or odd name to what batch_load takes", () => {
    const long = `${"🎸".repeat(130)}.wav`;
    const chosen: Record<string, string> = {
      "/u/1": long,
      "/u/2": "  a\tb\u0000c .wav",
    };
    byPath((path) => chosen[path]);
    const [first, second] = trackNamesFor(["/u/1", "/u/2"]) ?? [];
    expect(Array.from(first)).toHaveLength(MAX_TRACK_NAME_CHARS);
    expect(first).toBe("🎸".repeat(MAX_TRACK_NAME_CHARS));
    expect(second).toBe("abc");
  });

  it("leaves a path with no chosen name blank, so it keeps its own", () => {
    byPath((path) => (path === "/u/1" ? "a.wav" : undefined));
    expect(trackNamesFor(["/u/1", "/other.wav"])).toEqual(["a", ""]);
  });

  it("sends no names at all when no path has one, or on the desktop", () => {
    byPath(() => undefined);
    expect(trackNamesFor(["/a.wav", "/b.wav"])).toBeUndefined();
    originalNames.mockReturnValue(undefined);
    expect(trackNamesFor(["/a.wav", "/b.wav"])).toBeUndefined();
  });

  // Identical files share one stored path; the names go by position (#1354).
  it("names identical files on one path each after its own file", () => {
    originalNames.mockReturnValue(["one.wav", "two.wav"]);
    expect(trackNamesFor(["/u/same", "/u/same"])).toEqual(["one", "two"]);
  });
});
