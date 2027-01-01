/**
 * Vitest setup. Runs before each test file.
 *
 * Wires `@testing-library/jest-dom` matchers and stubs the Tauri IPC
 * surface so component code that imports `@tauri-apps/api` does not
 * crash in jsdom (where there is no `window.__TAURI_INTERNALS__`).
 *
 * Tests that need to assert on bridge calls should `vi.mock` the
 * `tauri-bridge` module directly — these stubs are just no-op fallbacks
 * so an unrelated import does not blow up.
 */

// First, before anything that loads React — see the module.
import "./slowScheduler";
import "@testing-library/jest-dom/vitest";
import { vi } from "vitest";

import { MEDIA_BASE } from "./mediaBase";

// Test files that touch no DOM run under `environment: "node"` (their
// `@vitest-environment node` docblock), where there is no `window`.
if (typeof window !== "undefined") {
  // @ts-expect-error - augment window for Tauri's internal IPC bridge.
  window.__TAURI_INTERNALS__ = {
    // `media_server_url` answers with a stand-in base, as the real command does
    // (`commands/media.rs`): the window reads files only through the media
    // server (#1370), so a mix or lane load asks for it first.
    invoke: vi.fn((cmd: string) =>
      Promise.resolve(cmd === "media_server_url" ? MEDIA_BASE : undefined),
    ),
    transformCallback: vi.fn(),
    ipc: vi.fn(),
  };
}

// jsdom does not implement HTMLMediaElement playback methods used by
// wavesurfer when a track is loaded. Stub them so any incidental import
// does not throw.
if (typeof window !== "undefined" && window.HTMLMediaElement) {
  window.HTMLMediaElement.prototype.play = vi
    .fn()
    .mockResolvedValue(undefined);
  window.HTMLMediaElement.prototype.pause = vi.fn();
  window.HTMLMediaElement.prototype.load = vi.fn();
}
