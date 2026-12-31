// @vitest-environment node
/**
 * Provider settings are saved in one call (ADR 0005, #716).
 *
 * Tauri matches the object's keys to `save_provider_settings`'s parameter
 * names (`provider`, `key`, `model`, `base_url`, `effort`, camel-cased), so
 * the keys are the contract. A field the caller leaves out goes as `null`,
 * which the backend reads as "leave it as it is": sent as `""` it would
 * clear the stored value. The two helpers are the same call with one field.
 */

import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  invoke,
}));

import {
  saveProviderSettings,
  setActiveModel,
  setActiveProvider,
} from "../lib/tauri-bridge";

const DURABLE = { persistent: true, reason: null };

beforeEach(() => {
  invoke.mockReset();
  invoke.mockResolvedValue(DURABLE);
});

describe("saveProviderSettings", () => {
  it("sends every field under the command's names, and what is left out as null", async () => {
    await expect(
      saveProviderSettings({ provider: "anthropic", key: "k", effort: "" }),
    ).resolves.toEqual(DURABLE);
    expect(invoke).toHaveBeenCalledWith("save_provider_settings", {
      provider: "anthropic",
      key: "k",
      model: null,
      baseUrl: null,
      effort: "",
    });
  });

  it("is what choosing a model and choosing a provider send", async () => {
    await setActiveModel("openai", "gpt-5");
    await setActiveProvider("ollama");
    expect(invoke.mock.calls).toEqual([
      [
        "save_provider_settings",
        { provider: "openai", key: null, model: "gpt-5", baseUrl: null, effort: null },
      ],
      [
        "save_provider_settings",
        { provider: "ollama", key: null, model: null, baseUrl: null, effort: null },
      ],
    ]);
  });
});
