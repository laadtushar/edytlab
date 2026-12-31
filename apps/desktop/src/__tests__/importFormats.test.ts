// @vitest-environment node
/**
 * Which files the picker offers (#764, #1120). M4A is offered on every
 * platform: ALAC (Apple Lossless) in it is decoded in the app everywhere, and
 * AAC in it by the operating system's decoder on macOS and Windows; on Linux
 * an AAC file is refused with a message naming AAC and Linux.
 * `crates/audio-decoder/tests/supported_extensions.rs` holds these lists equal
 * to the decoder's own.
 */

import { afterEach, describe, expect, it, vi } from "vitest";

import {
  BASE_EXTENSIONS,
  importExtensions,
  importFormatNames,
} from "../lib/importFormats";

afterEach(() => {
  vi.unstubAllGlobals();
});

const LINUX = { platform: "Linux x86_64", userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15" };
const MAC = { platform: "MacIntel", userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X) AppleWebKit/605.1.15" };
const WINDOWS = { platform: "Win32", userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/140" };

describe("importExtensions", () => {
  it.each([
    ["Linux", LINUX],
    ["macOS", MAC],
    ["Windows", WINDOWS],
  ])("offers m4a on %s", (_name, nav) => {
    vi.stubGlobal("navigator", nav);
    expect(importExtensions()).toEqual([...BASE_EXTENSIONS, "m4a"]);
    expect(importFormatNames()).toContain("m4a");
  });

  it("never offers a bare .aac file: only M4A is routed by codec", () => {
    for (const nav of [LINUX, MAC, WINDOWS]) {
      vi.stubGlobal("navigator", nav);
      expect(importExtensions()).not.toContain("aac");
      expect(importFormatNames()).not.toContain("aac");
    }
  });
});
