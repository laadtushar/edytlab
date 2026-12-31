/**
 * Saving a key in Settings after switching to a provider that had none closes
 * Settings and leaves the window usable: the welcome does not come back.
 *
 * Picking a provider with no stored key reports the app as keyless (#250),
 * which is right while the panel is open. The panel's Save then closed it
 * without saying the app has a key again, so the blocking welcome took its
 * place, over a key the keychain already held. Seen on Windows and in the
 * code on every platform, v0.12.0 included (31 Dec rig run 52912510370).
 */

import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("wavesurfer.js", async () => {
  const { wavesurferWith } = await import("./wavesurferStub");
  return wavesurferWith(() => ({ getDuration: () => 0 }));
});

import { type Args, appAnswer } from "./appHarness";
import App from "../App";

afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
});

function backend(saved: Args[]) {
  // Ollama (keyless) is active; Anthropic has no key until Save stores one.
  let active = "ollama";
  let anthropicKey = false;
  mockIPC(
    (cmd, a) => {
      const args = (a ?? {}) as Args;
      switch (cmd) {
        case "has_api_key":
          return true;
        case "get_active_provider":
          return active;
        case "has_api_key_for":
          return args.provider === "ollama" || (args.provider === "anthropic" && anthropicKey);
        case "save_provider_settings":
          // Picking a provider is a save with no key (setActiveProvider).
          active = String(args.provider);
          if (args.key) {
            saved.push(args);
            anthropicKey = true;
          }
          return { persistent: true, reason: null };
        case "list_models_for":
          return { models: [], source: "fallback", notice: null };
        case "get_active_model":
        case "get_base_url_for":
        case "default_base_url_for":
        case "get_effort_for":
          return null;
        case "ml_runtime_status":
          return { state: "missing", searched: [] };
        case "ml_model_status":
          return { model: "whisper-base", state: "not_downloaded", bytes: 0, size: 1 };
        case "get_crash_reports":
          return { enabled: false, available: false };
        case "chatgpt_status":
          return { state: "signed_out" };
        case "list_tracks":
          return [];
        default:
          return appAnswer(cmd);
      }
    },
    { shouldMockEvents: true },
  );
}

describe("Settings: switch to a provider with no key, then save one", () => {
  it("closes Settings without bringing the welcome back", async () => {
    const saved: Args[] = [];
    backend(saved);
    const user = userEvent.setup();
    render(<App />);

    await user.click(await screen.findByTestId("open-settings-button"));
    // The panel has read the active provider from the backend.
    await waitFor(() =>
      expect((screen.getByTestId("settings-provider-ollama") as HTMLInputElement).checked).toBe(true),
    );
    await user.click(screen.getByTestId("settings-provider-anthropic"));
    // The panel says the switch left the assistant without a key (#250).
    await screen.findByText(/has no API key stored/i);

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-made-up-test-key");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(saved).toHaveLength(1));
    expect(saved[0]).toMatchObject({ provider: "anthropic", key: "sk-ant-made-up-test-key" });
    await waitFor(() => expect(screen.queryByTestId("settings")).toBeNull());
    expect(screen.queryByText(/Welcome/)).toBeNull();
  });
});
